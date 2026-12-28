//! A bookmark links to a reply. Only the name the user accepts, the thread
//! ID and a fixed-size opaque message key are written, never the full reply.
use crate::file_lock::{FileLock, read_private};
use gtk::glib;
use serde_json::{Value, json};
use std::{fs, path::Path};

use super::{Key, Mark};

pub(super) type Result<T> = std::result::Result<T, &'static str>;
const CAP: usize = 256;
const MAX: u64 = 512 * 1024;
const INVALID: &str = "Could not read bookmarks. The existing file is unchanged.";
const PRIVATE: &str = "Check access to your private bookmarks folder.";
const STALE: &str = "Bookmarks changed in another window. Reopen to reload.";

impl Key {
    pub fn valid(&self) -> bool {
        crate::inbox::valid_id(&self.thread)
            && self
                .message
                .strip_prefix("message-")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    }
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 96 && !s.chars().any(char::is_control)
}
fn load_rows(data: &Value) -> Result<Vec<Mark>> {
    let Some(rows) = data["replies"]
        .as_array()
        .filter(|v| v.len() <= CAP && data["version"] == 1)
    else {
        return Err(INVALID);
    };
    let mut list = Vec::new();
    for row in rows {
        let name = row["name"]
            .as_str()
            .filter(|s| valid_name(s))
            .ok_or(INVALID)?;
        let key = Key {
            thread: row["thread"].as_str().ok_or(INVALID)?.into(),
            message: row["message"].as_str().ok_or(INVALID)?.into(),
        };
        if !key.valid() || list.iter().any(|m: &Mark| m.key == key) {
            return Err(INVALID);
        }
        list.push(Mark {
            key,
            name: name.into(),
        });
    }
    Ok(list)
}

pub(super) fn load(path: &Path) -> Result<Vec<Mark>> {
    let Some(bytes) = read_private(path, MAX).map_err(|_| PRIVATE)? else {
        return Ok(vec![]);
    };
    load_rows(&serde_json::from_slice(&bytes).map_err(|_| INVALID)?)
}

pub(super) fn change(
    path: Option<&Path>,
    before: &[Mark],
    key: &Key,
    name: Option<&str>,
) -> Result<Vec<Mark>> {
    if !key.valid() {
        return Err(INVALID);
    }
    let mut rows = before.to_vec();
    let found = rows.iter().position(|m| &m.key == key);
    if let Some(i) = found {
        rows.remove(i);
    }
    if let Some(name) = name.map(str::trim) {
        if !valid_name(name) {
            return Err("Give your bookmark a name of up to 96 characters.");
        }
        if rows.len() >= CAP {
            return Err("Remove a bookmark first. You can keep up to 256.");
        }
        rows.insert(
            0,
            Mark {
                key: key.clone(),
                name: name.into(),
            },
        );
    } else if found.is_none() {
        return Err(STALE);
    }
    let Some(path) = path else { return Ok(rows) };
    let _lock = FileLock::private_parent(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::WouldBlock {
            "Bookmarks busy. Try again."
        } else {
            PRIVATE
        }
    })?;
    if load(path)? != before {
        return Err(STALE);
    }
    if rows.is_empty() {
        fs::remove_file(path).map_err(|_| PRIVATE)?;
    } else {
        let records: Vec<_> = rows
            .iter()
            .map(|m| json!({"name":m.name,"thread":m.key.thread,"message":m.key.message}))
            .collect();
        let data = json!({"version":1,"replies":records}).to_string();
        glib::file_set_contents_full(
            path,
            data.as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|_| "Could not save your bookmarks.")?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    fn key(id: &str) -> Key {
        Key {
            thread: "demo-1".into(),
            message: crate::transcript::message_key("turn", id).unwrap(),
        }
    }

    #[test]
    fn exact_replies_survive_reload_and_stale_writes_are_rejected() {
        let folder = std::env::temp_dir().join(format!("bookmarks-{}", glib::uuid_string_random()));
        let path = folder.join("demo.json");
        let p = Some(path.as_path());
        let a = key("first-private-item");
        let b = key("second-private-item");
        let rows = change(p, &[], &a, Some("Łódź")).unwrap();
        assert_eq!(change(p, &[], &b, Some("stale")), Err(STALE));
        let rows = change(p, &rows, &b, Some("Łódź")).unwrap();
        assert_eq!(load(&path).unwrap(), rows);
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(!fs::read_to_string(&path).unwrap().contains("private"));
        let rows = change(p, &rows, &a, Some("renamed")).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, a);
        let rows = change(p, &rows, &b, None).unwrap();
        assert_eq!(rows[0].name, "renamed");
        assert!(change(p, &rows, &a, None).unwrap().is_empty());
        assert!(!path.exists());
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn reject_invalid_targets_and_labels() {
        let mut k = key("item");
        for s in [" ", "bad\nname", &"x".repeat(97)] {
            assert!(change(None, &[], &k, Some(s)).is_err());
        }
        k.thread = "../folder".into();
        assert!(!k.valid());
        k.thread = "good".into();
        k.message = "message-not-a-key".into();
        assert!(!k.valid());
        assert!(load_rows(&json!({"version":2,"replies":[]})).is_err());
    }
}
