//! The web composer sends file bytes on explicit Send. Never serialize a
//! path, app, skill, linked mention or a Codex-only delivery instruction.
use super::{Attachments, File, MAX_IMAGE, Payload, Version};
use gtk::{gio, glib, prelude::WidgetExt};
use serde_json::{Value, json};
use std::path::Path;

const LIMIT: &str = "ChatGPT accepts up to 10 files and 20 MiB in total here.";
const STALE: &str = "A file changed before upload. Check the attachments and send again.";
const UNSUPPORTED: &str = "Remove Codex references before attaching files to ChatGPT.";

pub(crate) struct Upload {
    name: String,
    source: Source,
}
enum Source {
    Disk(String, Version),
    Pasted(String),
}

impl Upload {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    fn read(path: &str, version: &Version) -> Option<Vec<u8>> {
        let bytes = super::inspect::read_bytes(Path::new(path), version)?;
        version.current(path).then_some(bytes)
    }
    pub(crate) fn for_plan(self) -> Result<native_chat::plan::Attachment, native_chat::Error> {
        let bytes = match self.source {
            Source::Pasted(b64) => glib::base64_decode(&b64),
            Source::Disk(path, version) => {
                Self::read(&path, &version).ok_or(native_chat::Error::AttachmentChanged)?
            }
        };
        Ok(native_chat::plan::Attachment {
            name: self.name,
            bytes,
        })
    }

    /// Runs on the bridge thread. Resolve all files before writing anything
    /// to the browser. Pin and compare the version before and after each read.
    fn payload(self) -> Result<Value, &'static str> {
        let (mime, base64) = match self.source {
            Source::Pasted(b64) => ("image/png".to_owned(), b64),
            Source::Disk(path, version) => {
                let bytes = Self::read(&path, &version).ok_or(STALE)?;
                let (kind, _) = gio::content_type_guess(
                    Some(Path::new(&self.name)),
                    Some(&bytes[..bytes.len().min(4096)]),
                );
                let mime = gio::content_type_get_mime_type(&kind)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "application/octet-stream".into());
                (mime, glib::base64_encode(&bytes).to_string())
            }
        };
        Ok(json!({"name":self.name,"mimeType":mime,"base64":base64}))
    }
}

pub(crate) fn encode(files: Vec<Upload>) -> Result<Vec<Value>, &'static str> {
    files.into_iter().map(Upload::payload).collect()
}

fn prepare(files: &[File]) -> Result<Vec<Upload>, &'static str> {
    if files.len() > 10
        || files
            .iter()
            .map(|f| f.version.as_ref().map_or(f.size, |v| v.2))
            .try_fold(0_u64, u64::checked_add)
            .is_none_or(|n| n > MAX_IMAGE)
    {
        return Err(LIMIT);
    }
    let mut names = std::collections::HashSet::new();
    let mut pasted = 0;
    let mut result = Vec::new();
    for file in files {
        if file.stale {
            return Err(STALE);
        }
        let (name, source) = match &file.payload {
            Payload::Paste(url) => {
                pasted += 1;
                let b64 = url
                    .strip_prefix("data:image/png;base64,")
                    .ok_or(UNSUPPORTED)?;
                let name = if pasted == 1 {
                    "Pasted image.png".to_owned()
                } else {
                    format!("Pasted image {pasted}.png")
                };
                (name, Source::Pasted(b64.into()))
            }
            Payload::Image | Payload::Text(_) | Payload::Local => {
                let version = file.version.clone().ok_or(UNSUPPORTED)?;
                if version.2 == 0 {
                    return Err("Remove empty files before uploading to ChatGPT.");
                }
                (file.name.clone(), Source::Disk(file.path.clone(), version))
            }
            _ => return Err(UNSUPPORTED),
        };
        if name.is_empty()
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
            || name.trim() != name
        {
            return Err("Rename this file before uploading it to ChatGPT.");
        }
        if !names.insert(name.to_lowercase()) {
            return Err("Use different filenames for each ChatGPT attachment.");
        }
        result.push(Upload { name, source });
    }
    Ok(result)
}
impl Attachments {
    pub fn uploads(&self) -> Result<Vec<Upload>, &'static str> {
        if !self.0.web.get() || !self.0.references.borrow().is_empty() {
            return Err(UNSUPPORTED);
        }
        prepare(&self.0.files.borrow())
    }
    pub fn show_upload_button(&self, visible: bool) {
        self.0.button.set_visible(visible);
    }
    pub fn set_web(&self, web: bool) {
        self.0
            .button
            .set_visible(!web || !crate::chat::native::registered());
        if self.0.web.replace(web) != web {
            self.0.button.set_tooltip_text(Some(if web {
                "Attach files · Ctrl+O\nSend uploads the original files to ChatGPT. Up to 10 files, 20 MiB total."
            } else {super::ATTACH_TIP}));
            self.0.render();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    #[test]
    fn exact_originals_without_paths_and_stale_rejection() {
        let dir = std::env::temp_dir().join(format!("chat-upload-{}", glib::uuid_string_random()));
        fs::create_dir(&dir).unwrap();
        let p = dir.join("drzewo.pdf");
        let bytes = b"%PDF-\0sample";
        fs::write(&p, bytes).unwrap();
        let other = dir.join("other");
        fs::write(&other, "changed").unwrap();
        let f = [File::load(p.clone()).unwrap()];
        let list = encode(prepare(&f).unwrap()).unwrap();
        let file = &list[0];
        assert_eq!(file["name"], "drzewo.pdf");
        assert_eq!(file["mimeType"], "application/pdf");
        assert_eq!(glib::base64_decode(file["base64"].as_str().unwrap()), bytes);
        assert!(!file.to_string().contains(dir.to_str().unwrap()));
        let plan = prepare(&f).unwrap().pop().unwrap().for_plan().unwrap();
        assert_eq!(plan.name, "drzewo.pdf");
        assert_eq!(plan.bytes, bytes);
        let pending = prepare(&f).unwrap().pop().unwrap();
        let staged = prepare(&f).unwrap();
        fs::remove_file(&p).unwrap();
        symlink(&other, &p).unwrap();
        assert!(matches!(
            pending.for_plan(),
            Err(native_chat::Error::AttachmentChanged)
        ));
        assert_eq!(encode(staged), Err(STALE));
        fs::remove_file(p).unwrap();
        fs::remove_file(other).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn clipboard_names_are_unique_and_limits_apply_to_full_files() {
        let paste = || File {
            name: "Pasted image.png".into(),
            path: String::new(),
            size: 3,
            payload: Payload::Paste("data:image/png;base64,YWJj".into()),
            version: None,
            stale: false,
        };
        let files = encode(prepare(&[paste(), paste()]).unwrap()).unwrap();
        assert_eq!(
            files[1],
            json!({"name":"Pasted image 2.png","mimeType":"image/png","base64":"YWJj"})
        );
        let disk = |name: &str, n| File {
            name: name.into(),
            path: "/project/file".into(),
            size: 0,
            payload: Payload::Local,
            version: Some(Version(1, 1, n, 0, 0, 0, 0)),
            stale: false,
        };
        assert!(prepare(&[disk("a", MAX_IMAGE), paste()]).is_err());
        assert!(prepare(&[disk("a", 0)]).is_err());
        assert!(prepare(&[disk("a", 3), disk("A", 2)]).is_err());
        assert!(
            prepare(&[File {
                payload: Payload::Skill,
                ..paste()
            }])
            .is_err()
        );
        assert!(prepare(&(0..11).map(|_| paste()).collect::<Vec<_>>()).is_err());
    }
}
