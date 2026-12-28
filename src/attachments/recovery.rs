//! A persisted path has no permission to read the file. Rebuild an inert
//! chip first. Only the inspector's Check file action may open that path.
use super::*;
use std::collections::HashSet;

const PNG: &str = "data:image/png;base64,";
const PASTED: usize = 1024 * 1024;
const INVALID: &str = "Invalid saved attachments. Choose the files again.";
const CHANGED: &str = "File changed or missing. Remove this attachment and choose the file again.";
const UNSUPPORTED: &str = "Extracted text, skills and mentions cannot be saved with a draft.";
const LARGE: &str = "Draft recovery supports up to 1 MiB of pasted PNGs per draft.";
type Result<T> = std::result::Result<T, &'static str>;

fn digest(data: &[u8]) -> Result<String> {
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, data)
        .map(|s| s.to_string())
        .ok_or(INVALID)
}

#[derive(Clone, PartialEq)]
pub(super) enum Kind {
    Image,
    Text(String),
    Path,
}
impl Kind {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Image => "IMG",
            Self::Text(_) => "TEXT",
            Self::Path => "PATH",
        }
    }

    fn selected(file: &File) -> Result<Self> {
        match &file.payload {
            Payload::Image => Ok(Self::Image),
            Payload::Text(s) => Ok(Self::Text(digest(s.as_bytes())?)),
            Payload::Local => Ok(Self::Path),
            _ => Err(UNSUPPORTED),
        }
    }

    pub(super) fn matches(&self, file: &File) -> bool {
        Self::selected(file).is_ok_and(|kind| kind == *self)
    }

    pub(super) fn check(&self, path: &Path, expected: &Version) -> Result<File> {
        // Verify the exact descriptor before reading even the first byte.
        // Selection pins regular files without following symlinks. File::read
        // verifies the path and descriptor again around the bounded read.
        let (source, reader) = crate::explorer::Selection::for_path(path)
            .and_then(|s| s.open())
            .map_err(|_| CHANGED)?;
        if source != path || &Version::from(&reader.metadata().map_err(|_| CHANGED)?) != expected {
            return Err(CHANGED);
        }
        let next = File::read(source, reader).map_err(|_| CHANGED)?;
        if next.version.as_ref() != Some(expected) || !self.matches(&next) {
            return Err(CHANGED);
        }
        Ok(next)
    }
}

fn valid_path(path: &str) -> bool {
    path.len() < 4096
        && !path.chars().any(char::is_control)
        && path.strip_prefix('/').is_some_and(|p| {
            p.split('/')
                .all(|part| !matches!(part, "" | "." | "..") && part.len() <= 255)
        })
        && !["/proc", "/sys", "/dev"]
            .iter()
            .any(|root| Path::new(path).starts_with(root))
}

fn png_bytes(data: &str, remaining: &mut usize) -> Result<Vec<u8>> {
    if data.len() > remaining.div_ceil(3) * 4 {
        return Err(LARGE);
    }
    if !data.is_ascii() || data.contains('\0') {
        return Err(INVALID);
    }
    let bytes = glib::base64_decode(data);
    *remaining = remaining.checked_sub(bytes.len()).ok_or(LARGE)?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
        || bytes.len() < 57
        || glib::base64_encode(&bytes).as_str() != data
    {
        return Err(INVALID);
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 32_000_000 {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn capture(files: &[File], mentions: bool, error: bool) -> Result<Value> {
    if mentions {
        return Err(UNSUPPORTED);
    }
    if files.is_empty() {
        return Ok(Value::Null);
    }
    if error || files.len() > MAX_FILES {
        return Err(INVALID);
    }
    let mut left = PASTED;
    let mut rows = Vec::new();
    for file in files {
        if let Payload::Paste(uri) = &file.payload {
            let data = uri.strip_prefix(PNG).ok_or(INVALID)?;
            let bytes = png_bytes(data, &mut left)?;
            rows.push(json!({"png":data, "sha256":digest(&bytes)?}));
            continue;
        }
        let kind = match &file.payload {
            Payload::Recover(kind) => kind.clone(),
            _ if file.stale => return Err(CHANGED),
            _ => Kind::selected(file)?,
        };
        let Version(dev, ino, size, mt, mn, ct, cn) = file.version.as_ref().ok_or(INVALID)?;
        if !valid_path(&file.path) {
            return Err(INVALID);
        }
        let mut row = json!({"path":file.path, "kind":kind.label(),
            "version":[dev,ino,size,mt,mn,ct,cn]});
        if let Kind::Text(hash) = kind {
            row["sha256"] = Value::String(hash);
        }
        rows.push(row);
    }
    Ok(Value::Array(rows))
}

fn disk(row: &Value, fields: usize) -> Result<File> {
    let path = row["path"]
        .as_str()
        .filter(|p| valid_path(p))
        .ok_or(INVALID)?;
    let [dev, ino, size, mt, mn, ct, cn] = row["version"].as_array().ok_or(INVALID)?.as_slice()
    else {
        return Err(INVALID);
    };
    let ns = |n: &Value| {
        n.as_i64()
            .filter(|v| (0..1_000_000_000).contains(v))
            .ok_or(INVALID)
    };
    let size = size
        .as_u64()
        .filter(|&n| n <= i64::MAX as u64)
        .ok_or(INVALID)?;
    let version = Version(
        dev.as_u64().ok_or(INVALID)?,
        ino.as_u64().filter(|&n| n > 0).ok_or(INVALID)?,
        size,
        mt.as_i64().ok_or(INVALID)?,
        ns(mn)?,
        ct.as_i64().ok_or(INVALID)?,
        ns(cn)?,
    );
    let (kind, size) = match row["kind"].as_str() {
        Some("TEXT") if fields == 4 && size <= MAX_TEXT => {
            let hash = row["sha256"]
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or(INVALID)?;
            (Kind::Text(hash.into()), size)
        }
        Some("IMG") if fields == 3 && (3..=MAX_IMAGE).contains(&size) => (Kind::Image, size),
        Some("PATH") if fields == 3 => (Kind::Path, 0),
        _ => return Err(INVALID),
    };
    Ok(File {
        name: filename(path).into(),
        path: path.into(),
        size,
        payload: Payload::Recover(kind),
        version: Some(version),
        stale: true,
    })
}

impl Attachments {
    pub fn recovery(&self) -> Result<Value> {
        if self.pending() {
            return Err("Finish reading the attachment before saving this draft.");
        }
        capture(
            &self.0.files.borrow(),
            !self.0.references.borrow().is_empty(),
            self.0.error.borrow().is_some(),
        )
    }
}

impl Snapshot {
    pub fn recovery(&self) -> Result<Value> {
        capture(
            &self.files,
            !self.references.is_empty(),
            self.error.is_some(),
        )
    }

    pub fn recover(value: &Value) -> Result<Self> {
        if value.is_null() {
            return Ok(Self::default());
        }
        let rows = value
            .as_array()
            .filter(|a| (1..=MAX_FILES).contains(&a.len()))
            .ok_or(INVALID)?;
        let mut left = PASTED;
        let mut total = 0;
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for row in rows {
            let fields = row.as_object().ok_or(INVALID)?.len();
            let file = if let Some(data) = row["png"].as_str() {
                let bytes = png_bytes(data, &mut left)?;
                if fields != 2 || row["sha256"] != digest(&bytes)? {
                    return Err(INVALID);
                }
                File {
                    name: "Pasted image.png".into(),
                    path: String::new(),
                    size: bytes.len() as u64,
                    payload: Payload::Paste(format!("{PNG}{data}")),
                    version: None,
                    stale: false,
                }
            } else {
                let file = disk(row, fields)?;
                if !seen.insert(file.path.clone()) {
                    return Err(INVALID);
                }
                file
            };
            total += file.size;
            if total > MAX_TOTAL {
                return Err(INVALID);
            }
            files.push(file);
        }
        Ok(Self {
            files,
            ..Self::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const SAMPLE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    fn check(file: &File) -> Result<File> {
        let Payload::Recover(kind) = &file.payload else {
            panic!("expected inert file")
        };
        kind.check(Path::new(&file.path), file.version.as_ref().unwrap())
    }

    #[test]
    fn references_require_review_and_preserve_the_original_delivery() {
        let dir = std::env::temp_dir().join(format!("saved-{}", glib::uuid_string_random()));
        fs::create_dir(&dir).unwrap();
        let text = dir.join("żółw.txt");
        let image = dir.join("icon.png");
        let path = dir.join("notes.bin");
        fs::write(&text, "unsent contents").unwrap();
        fs::write(&image, glib::base64_decode(SAMPLE)).unwrap();
        fs::write(&path, [0, 1, 2]).unwrap();
        let original = Snapshot {
            files: [&text, &image, &path]
                .into_iter()
                .map(|p| File::load(p.clone()).unwrap())
                .collect(),
            ..Default::default()
        };
        let mut data = original.recovery().unwrap();
        assert!(!data.to_string().contains("unsent contents"));
        assert!(!data.to_string().contains(SAMPLE));
        let restored = Snapshot::recover(&data).unwrap();
        assert_eq!(restored.recovery().unwrap(), data);
        let mut input = vec![json!({"type":"text","text":"draft"})];
        for (f, expected) in restored.files.iter().zip(["TEXT", "IMG", "PATH"]) {
            assert!(f.stale && !f.current());
            f.add(&mut input);
            assert_eq!(check(f).unwrap().kind(), expected);
        }
        assert_eq!(input, [json!({"type":"text","text":"draft"})]);

        data[0]["sha256"] = json!("0".repeat(64));
        assert!(check(&Snapshot::recover(&data).unwrap().files[0]).is_err());
        fs::write(&text, "edited contents").unwrap();
        fs::remove_file(&image).unwrap();
        symlink(&text, &image).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(restored.files.iter().all(|f| check(f).is_err()));
        fs::remove_file(image).unwrap();
        fs::remove_file(text).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn invalid_or_duplicate_references_reject_the_whole_draft() {
        let row = json!({"path":"/demo/notes.bin","kind":"PATH","version":[1,2,3,4,5,6,7]});
        for path in [
            "relative",
            "/demo/../other",
            "/demo//file",
            "/demo/./file",
            "/demo/\0bad",
            "/proc/self/fd/1",
        ] {
            let mut bad = row.clone();
            bad["path"] = json!(path);
            assert!(Snapshot::recover(&json!([row, bad])).is_err());
        }
        for kind in ["APP", "SKILL", "TEXT", "unknown"] {
            let mut bad = row.clone();
            bad["kind"] = json!(kind);
            assert!(Snapshot::recover(&json!([bad])).is_err());
        }
        let mut bad = row.clone();
        bad["version"][4] = json!(1_000_000_000);
        assert!(Snapshot::recover(&json!([bad])).is_err());
        assert!(Snapshot::recover(&json!([row, row])).is_err());
        assert!(Snapshot::recover(&Value::Array(vec![row; MAX_FILES + 1])).is_err());
    }

    #[test]
    fn pasted_png_is_bounded_and_checked_before_restoring() {
        let file = File {
            name: "Pasted image.png".into(),
            path: String::new(),
            payload: Payload::Paste(format!("{PNG}{SAMPLE}")),
            size: glib::base64_decode(SAMPLE).len() as u64,
            version: None,
            stale: false,
        };
        let mut data = capture(&[file], false, false).unwrap();
        let restored = Snapshot::recover(&data).unwrap();
        assert_eq!(restored.recovery().unwrap(), data);
        assert!(matches!(restored.files[0].payload, Payload::Paste(_)));
        let mut left = glib::base64_decode(SAMPLE).len();
        assert!(png_bytes(SAMPLE, &mut left).is_ok());
        assert_eq!(png_bytes(SAMPLE, &mut left), Err(LARGE));
        data[0]["sha256"] = json!("0".repeat(64));
        assert!(Snapshot::recover(&data).is_err());
        data[0]["png"] = json!("not an image");
        assert!(Snapshot::recover(&data).is_err());
    }

    #[test]
    fn empty_errors_do_not_create_drafts_and_mentions_are_not_silently_removed() {
        assert_eq!(capture(&[], false, true), Ok(Value::Null));
        assert!(Snapshot::recover(&Value::Null).unwrap().is_empty());
        assert_eq!(capture(&[], true, false), Err(UNSUPPORTED));
        let tag = File {
            name: "test".into(),
            path: "app://demo".into(),
            size: 0,
            payload: Payload::App,
            version: None,
            stale: false,
        };
        assert_eq!(capture(&[tag], false, false), Err(UNSUPPORTED));
    }
}
