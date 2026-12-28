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

fn text_from(file: &mut fs::File, path: &str) -> Result<String, &'static str> {
    let mut sig = [0; 5];
    file.read_exact_at(&mut sig, 0)
        .map_err(|_| "Cannot read document header.")?;
    let text = match extension(path).as_str() {
        "pdf" if &sig == b"%PDF-" => {
            let raw = preview::run(
                file,
                "/usr/bin/pdftotext",
                &["-enc", "UTF-8", "-nopgbrk", "-", "-"],
                MAX_TEXT as usize,
            )
            .map_err(|_| "Check pdftotext and use an unlocked PDF with up to 64 KiB of text.")?;
            String::from_utf8(raw).map_err(|_| "Document text is not UTF-8.")?
        }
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
        _ => return Err("File contents do not match the document format."),
    };
    validate_text(text)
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
    pub(super) fn extract(path: &Path, version: Version) -> Result<Self, String> {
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
        let text = text_from(&mut reader, &next.path)?;
        if Version::from(&reader.metadata().map_err(|_| CHANGED)?) != version || !next.current() {
            return Err(CHANGED.into());
        }
        next.size = text.len() as u64;
        next.payload = Payload::Extracted(text);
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
            assert!(File::extract(&path, version.clone()).is_err());
            fs::write(&path, "edited").unwrap();
            assert_eq!(File::extract(&path, version).err().unwrap(), CHANGED);
        }
        let path = dir.join("no-extension");
        fs::write(&path, "%PDF-1.0\n").unwrap();
        assert_eq!(File::load(path).unwrap().kind(), "PATH");
        fs::remove_dir_all(dir).unwrap();
    }
}
