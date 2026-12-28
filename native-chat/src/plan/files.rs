//! Inline inputs for the current Responses request only. The caller supplies
//! already reviewed bytes, never a path, remote URL or reusable file ID.
use super::{Error, Value, json};
use base64::{Engine, engine::general_purpose::STANDARD};

pub struct Attachment {
    pub name: String,
    pub bytes: Vec<u8>,
}

const TOTAL: usize = 20 * 1024 * 1024;
const TEXT: usize = 1024 * 1024;

impl Attachment {
    fn image(&self) -> Option<&'static str> {
        let b = &self.bytes;
        if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some("image/png")
        } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
            Some("image/jpeg")
        } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
            Some("image/webp")
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            Some("image/gif")
        } else {
            None
        }
    }

    fn encode(self, text_bytes: &mut usize) -> Result<Value, Error> {
        let name = self.name;
        let b = self.bytes;
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let office = b.starts_with(b"PK\x03\x04");
        let binary = b.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
        let mime =
            match ext.as_str() {
                "pdf" if b.starts_with(b"%PDF-") => "application/pdf",
                "docx" if office => {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                }
                "xlsx" if office => {
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                }
                "pptx" if office => {
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation"
                }
                "odt" if office => "application/vnd.oasis.opendocument.text",
                "doc" if binary => "application/msword",
                "xls" if binary => "application/vnd.ms-excel",
                "ppt" if binary => "application/vnd.ms-powerpoint",
                "rtf" if b.starts_with(b"{\\rtf") => "application/rtf",
                "csv" | "tsv" if !b.contains(&0) && std::str::from_utf8(&b).is_ok() => {
                    if ext == "csv" { "text/csv" } else { "text/tsv" }
                }
                "pdf" | "docx" | "pptx" | "xlsx" | "odt" | "doc" | "xls" | "ppt" | "rtf"
                | "png" | "jpg" | "jpeg" | "gif" | "webp" => return Err(Error::UnsupportedFile),
                _ => {
                    *text_bytes += b.len();
                    if *text_bytes > TEXT {
                        return Err(Error::AttachmentSize);
                    }
                    let text = String::from_utf8(b).map_err(|_| Error::UnsupportedFile)?;
                    if text
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t' | '\u{c}'))
                    {
                        return Err(Error::UnsupportedFile);
                    }
                    return Ok(
                        json!({"type":"input_text","text":format!("Attached file {name}\n{text}")}),
                    );
                }
            };
        let data = format!("data:{mime};base64,{}", STANDARD.encode(b));
        Ok(json!({"type":"input_file","filename":name,"file_data":data}))
    }
}

pub(super) fn content(text: &str, files: Vec<Attachment>) -> Result<Value, Error> {
    if files.is_empty() {
        return Ok(Value::String(text.into()));
    }
    if files.len() > 10
        || files
            .iter()
            .try_fold(0usize, |n, f| n.checked_add(f.bytes.len()))
            .is_none_or(|n| n > TOTAL)
    {
        return Err(Error::AttachmentSize);
    }
    let mut parts = vec![json!({"type":"input_text","text":text})];
    let mut text_bytes = 0;
    for file in files {
        let name = &file.name;
        if file.bytes.is_empty()
            || name.trim().is_empty()
            || name.trim() != name
            || name.len() > 255
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(Error::UnsupportedFile);
        }
        let part = if let Some(mime) = file.image() {
            let url = format!("data:{mime};base64,{}", STANDARD.encode(file.bytes));
            json!({"type":"input_image","image_url":url})
        } else {
            file.encode(&mut text_bytes)?
        };
        parts.push(part);
    }
    Ok(Value::Array(parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str, bytes: &[u8]) -> Attachment {
        Attachment {
            name: name.into(),
            bytes: bytes.to_vec(),
        }
    }
    #[test]
    fn typed_parts_preserve_order_and_bytes() {
        let files = vec![
            file("test.png", b"\x89PNG\r\n\x1a\nabc"),
            file("lake.odt", b"PK\x03\x04demo"),
            file("trees.rs", "żółw".as_bytes()),
            file("lake.pdf", b"%PDF-1.6"),
        ];
        let parts = content("inspect", files).unwrap();
        assert_eq!(parts[0], json!({"type":"input_text","text":"inspect"}));
        assert_eq!(parts[1]["type"], "input_image");
        assert_eq!(
            parts[1]["image_url"],
            format!(
                "data:image/png;base64,{}",
                STANDARD.encode(b"\x89PNG\r\n\x1a\nabc")
            )
        );
        assert_eq!(parts[2]["filename"], "lake.odt");
        assert_eq!(
            parts[2]["file_data"],
            format!(
                "data:application/vnd.oasis.opendocument.text;base64,{}",
                STANDARD.encode(b"PK\x03\x04demo")
            )
        );
        assert_eq!(parts[3]["text"], "Attached file trees.rs\nżółw");
        assert_eq!(parts[4]["type"], "input_file");
        assert_eq!(parts[4]["filename"], "lake.pdf");
        assert_eq!(content("more", vec![]).unwrap(), "more");
    }
    #[test]
    fn reject_bad_batch_before_network() {
        for bad in [
            file("x.pdf", b"absent"),
            file("x.txt", b"x\0y"),
            file("x.tar", &[255, 0, 8]),
            file("folder/f.txt", b"data"),
            file("bad\nname", b"data"),
        ] {
            assert_eq!(
                content("test", vec![file("a.txt", b"one"), bad]),
                Err(Error::UnsupportedFile)
            );
        }
        assert_eq!(
            content("test", vec![file("a.txt", &vec![b'a'; TEXT + 1])]),
            Err(Error::AttachmentSize)
        );
        assert_eq!(
            content("test", (0..11).map(|_| file("x", b"x")).collect()),
            Err(Error::AttachmentSize)
        );
    }
}
