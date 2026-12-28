//! Explicit text extraction for a path chip. Converters receive only the
//! validated descriptor, with the same resource limits as the preview pane.
use super::*;
use crate::{explorer::Selection, preview};
use std::os::unix::fs::FileExt;

const CHANGED: &str = "File changed or missing. Close and inspect the attachment again.";
const TOO_LONG: &str = "Text exceeds 64 KiB. Share the path or attach a shorter excerpt.";

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn supported(path: &str) -> bool {
    matches!(extension(path).as_str(), "pdf" | "odt" | "docx")
}

pub(super) fn pdf(path: &str) -> bool {
    extension(path) == "pdf"
}

// Empty means the entire PDF. Bound the number of Poppler runs, never
// expand a pasted range into a list of individual page numbers.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Pages(Vec<(u32, u32)>);

impl Pages {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        const SYNTAX: &str = "Enter pages like 2-4, 7 or leave blank for all.";
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(Self::default());
        }
        if raw.len() > 256 {
            return Err(SYNTAX);
        }
        let mut spans = Vec::new();
        let mut previous = 0;
        let number = |s: &str| {
            let s = s.trim();
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse::<u32>().ok())
                .flatten()
                .filter(|&n| n > 0 && n <= i32::MAX as u32)
                .ok_or(SYNTAX)
        };
        for part in raw.split(',') {
            if spans.len() == 8 {
                return Err("Choose up to eight page ranges at once.");
            }
            let (start, end) = part.split_once(['-', '–']).unwrap_or((part, part));
            let (start, end) = (number(start)?, number(end)?);
            if start <= previous || start > end {
                return Err("Use ascending page numbers without overlaps.");
            }
            spans.push((start, end));
            previous = end;
        }
        Ok(Self(spans))
    }

    pub fn selection(&self) -> Option<String> {
        (!self.0.is_empty()).then(|| {
            self.0
                .iter()
                .map(|(a, b)| {
                    if a == b {
                        a.to_string()
                    } else {
                        format!("{a}-{b}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
    }

    pub fn label(&self, name: &str) -> String {
        match self.selection() {
            None => format!("TEXT  {name}"),
            Some(pages) => {
                let unit = if pages.contains([',', '-']) {
                    "pp."
                } else {
                    "p."
                };
                format!("TEXT  {name} · {unit} {pages}")
            }
        }
    }

    fn check(&self, info: &[u8]) -> Result<(), String> {
        let info = String::from_utf8_lossy(info);
        let mut counts = info
            .lines()
            .filter_map(|line| line.strip_prefix("Pages:")?.trim().parse::<u32>().ok());
        let (Some(count @ 1..), None) = (counts.next(), counts.next()) else {
            return Err("Could not check the PDF page count.".into());
        };
        if self.0.last().is_some_and(|(_, end)| *end > count) {
            return Err(format!("The last page is {count}. Adjust the selection."));
        }
        Ok(())
    }

    fn extract(&self, file: &mut fs::File) -> Result<String, String> {
        const ARGS: &[&str] = &["-enc", "UTF-8", "-nopgbrk", "-", "-"];
        const ERROR: &str = "Choose fewer pages (64 KiB maximum) or check the PDF and pdftotext.";
        let mut raw = Vec::new();
        if self.0.is_empty() {
            raw = preview::run(file, "/usr/bin/pdftotext", ARGS, MAX_TEXT as usize)
                .map_err(|_| ERROR)?;
        } else {
            // Poppler silently clamps an out-of-range last page. Verify it
            // before extracting anything from this same checked descriptor.
            let info = preview::run(file, "/usr/bin/pdfinfo", &["-"], 128 * 1024)
                .map_err(|_| "Check pdfinfo and use an unlocked PDF.")?;
            self.check(&info)?;
            for (start, end) in &self.0 {
                if !raw.is_empty() {
                    raw.push(b'\n');
                }
                let (start, end) = (start.to_string(), end.to_string());
                let mut args = vec!["-f", start.as_str(), "-l", end.as_str()];
                args.extend_from_slice(ARGS);
                let remaining = (MAX_TEXT as usize).checked_sub(raw.len()).ok_or(TOO_LONG)?;
                let bytes = preview::run(file, "/usr/bin/pdftotext", &args, remaining)
                    .map_err(|_| ERROR)?;
                raw.extend_from_slice(&bytes);
            }
        }
        String::from_utf8(raw).map_err(|_| "Document text is not UTF-8.".to_owned())
    }
}

fn text_from(file: &mut fs::File, path: &str, pages: &Pages) -> Result<String, String> {
    let mut sig = [0; 5];
    file.read_exact_at(&mut sig, 0)
        .map_err(|_| "Cannot read document header.")?;
    let text = match extension(path).as_str() {
        "pdf" if &sig == b"%PDF-" => pages.extract(file)?,
        _ if !pages.0.is_empty() => return Err("Page selection requires a PDF.".into()),
        ext @ ("docx" | "odt") if sig.starts_with(b"PK\x03\x04") => {
            let part = if ext == "odt" {
                "content.xml"
            } else {
                "word/document.xml"
            };
            let raw = preview::run(
                file,
                "/usr/bin/unzip",
                &["-p", "/proc/self/fd/0", part],
                8 * 1024 * 1024,
            )
            .map_err(|_| "Check unzip and use an unlocked document with up to 8 MiB of XML.")?;
            preview::office_text(&raw)
                .map_err(|_| "No readable paragraphs. Use a smaller document or share the path.")?
        }
        _ => return Err("File contents do not match the document format.".into()),
    };
    validate_text(text).map_err(String::from)
}

fn validate_text(text: String) -> Result<String, &'static str> {
    if text.len() as u64 > MAX_TEXT {
        Err(TOO_LONG)
    } else if text.contains('\0') || text.trim().is_empty() {
        Err("No readable text. Scanned pages need OCR first.")
    } else {
        Ok(text)
    }
}

impl File {
    pub(super) fn extract(path: &Path, version: Version, pages: Pages) -> Result<Self, String> {
        let (path, mut reader) = Selection::for_path(path)
            .and_then(Selection::open)
            .map_err(|_| CHANGED)?;
        let mut next =
            Self::read(path, reader.try_clone().map_err(|_| CHANGED)?).map_err(|_| CHANGED)?;
        if next.version.as_ref() != Some(&version) || !matches!(next.payload, Payload::Local) {
            return Err(CHANGED.into());
        }
        if version.2 > 128 * 1024 * 1024 {
            return Err("File exceeds the 128 MiB extraction limit.".into());
        }
        let text = text_from(&mut reader, &next.path, &pages)?;
        if Version::from(&reader.metadata().map_err(|_| CHANGED)?) != version || !next.current() {
            return Err(CHANGED.into());
        }
        next.size = text.len() as u64;
        next.payload = Payload::Extracted(text, pages);
        Ok(next)
    }

    pub(super) fn path_only(&self) -> Self {
        Self {
            name: self.name.clone(),
            path: self.path.clone(),
            version: self.version.clone(),
            size: 0,
            payload: Payload::Local,
            stale: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges_are_explicit_ordered_and_bounded() {
        assert_eq!(Pages::parse("  ").unwrap().selection(), None);
        let pages = Pages::parse(" 02 – 04, 7, 9-9 ").unwrap();
        assert_eq!(pages.selection().as_deref(), Some("2-4, 7, 9"));
        assert!(pages.check(b"Title: Travel\nPages: 9\n").is_ok());
        assert!(pages.check(b"Pages: 8\n").is_err());
        assert!(pages.check(b"Pages: missing\n").is_err());
        assert!(
            pages
                .check(b"Title: heading\nPages: 90\nPages: 6\n")
                .is_err()
        );
        assert_eq!(
            Pages::parse("4").unwrap().label("guide.pdf"),
            "TEXT  guide.pdf · p. 4"
        );
        for invalid in [
            "0",
            "1-",
            "-2",
            "1, 0",
            "1, ",
            "4, 2",
            "9-7",
            "4-8,8",
            "1-2-3",
            "1,2,3,4,5,6,7,8,9",
            "2147483648",
            "1 - +2",
            "1.5",
            "2\n3",
        ] {
            assert!(Pages::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn extracted_text_is_never_trimmed_or_truncated() {
        let body = format!("\n{}\n", "ł".repeat((MAX_TEXT as usize - 2) / 2));
        assert_eq!(body.len(), MAX_TEXT as usize);
        assert_eq!(validate_text(body.clone()).unwrap(), body);
        assert_eq!(validate_text(body + "a").unwrap_err(), TOO_LONG);
        for invalid in ["", "\r\n\t ", "prefix\0hidden"] {
            assert!(validate_text(invalid.into()).is_err());
        }
    }

    #[test]
    fn documents_start_as_paths_even_when_their_bytes_are_valid_utf8() {
        let dir = std::env::temp_dir().join(format!("document-{}", glib::uuid_string_random()));
        fs::create_dir(&dir).unwrap();
        for name in ["draft.PDF", "draft.Docx", "draft.odt"] {
            let path = dir.join(name);
            fs::write(&path, "valid UTF-8 but invalid document bytes").unwrap();
            let file = File::load(path.clone()).unwrap();
            assert!(supported(&file.path));
            assert_eq!(file.kind(), "PATH");
            let version = file.version.unwrap();
            assert!(File::extract(&path, version.clone(), Pages::default()).is_err());
            fs::write(&path, "edited").unwrap();
            assert_eq!(
                File::extract(&path, version, Pages::default())
                    .err()
                    .unwrap(),
                CHANGED
            );
        }
        let path = dir.join("no-extension");
        fs::write(&path, "%PDF-1.0\n").unwrap();
        assert_eq!(File::load(path).unwrap().kind(), "PATH");
        fs::remove_dir_all(dir).unwrap();
    }
}
