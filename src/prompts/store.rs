//! Explicit local saves. Account IDs only choose the private directory.
//! Serialize read/compare/write across independent GTK windows.
use gtk::glib;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) const MAX: usize = 64 * 1024;
const TOTAL: usize = 1024 * 1024;
const MAX_ROWS: usize = 128;
const PRIVATE: &str = "Check permissions on your saved prompts folder.";
const INVALID: &str = "Could not read the prompt library. The file was left unchanged.";
const STALE: &str = "Another window changed the library. Reopen Saved prompts to reload.";
pub(super) type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Prompt {
    pub name: String,
    pub text: String,
}

impl Prompt {
    pub fn new(name: &str, text: &str) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("Give the prompt a name of up to 80 characters.");
        }
        if text.trim().is_empty() || text.contains('\0') || text.len() > MAX {
            return Err("Enter prompt text up to 64 KiB.");
        }
        Ok(Self {
            name: name.into(),
            text: text.into(),
        })
    }
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty() || self.name.to_lowercase().contains(q) || self.text.to_lowercase().contains(q)
    }
}
pub(super) fn changed(
    old: &[Prompt],
    index: Option<usize>,
    row: Option<Prompt>,
) -> Result<Vec<Prompt>> {
    let mut next = old.to_vec();
    if let Some(i) = index {
        if i >= next.len() {
            return Err(STALE);
        }
        next.remove(i);
    }
    if let Some(row) = row {
        let name = row.name.to_lowercase();
        if next.iter().any(|r| r.name.to_lowercase() == name) {
            return Err("A prompt with this name already exists.");
        }
        next.insert(0, row);
    }
    validate(&next)?;
    Ok(next)
}
fn validate(rows: &[Prompt]) -> Result<()> {
    if rows.len() > MAX_ROWS
        || rows
            .iter()
            .map(|p| p.text.len() + p.name.len())
            .sum::<usize>()
            > TOTAL
    {
        return Err("Library full. Keep up to 128 prompts and 1 MiB of text.");
    }
    Ok(())
}
fn regular(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.nlink() == 1 && m.mode() & 0o077 == 0 => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(PRIVATE),
    }
}
pub(super) fn load(path: &Path) -> Result<Vec<Prompt>> {
    if !regular(path)? {
        return Ok(vec![]);
    }
    let mut raw = vec![];
    let cap = 6 * TOTAL as u64 + 8192;
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| PRIVATE)?
        .take(cap + 1)
        .read_to_end(&mut raw)
        .map_err(|_| INVALID)?;
    if raw.len() as u64 > cap {
        return Err(INVALID);
    }
    let data: Value = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    let array = data["prompts"].as_array().ok_or(INVALID)?;
    if data["version"] != 1 || array.len() > MAX_ROWS {
        return Err(INVALID);
    }
    let mut rows = vec![];
    for value in array {
        let p = Prompt::new(
            value["name"].as_str().ok_or(INVALID)?,
            value["text"].as_str().ok_or(INVALID)?,
        )
        .map_err(|_| INVALID)?;
        if rows
            .iter()
            .any(|r: &Prompt| r.name.to_lowercase() == p.name.to_lowercase())
        {
            return Err(INVALID);
        }
        rows.push(p)
    }
    validate(&rows)?;
    Ok(rows)
}

pub(super) fn save(path: &Path, before: &[Prompt], rows: &[Prompt]) -> Result<()> {
    validate(rows)?;
    let dir = path.parent().ok_or(PRIVATE)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|_| PRIVATE)?;
    let m = dir.symlink_metadata().map_err(|_| PRIVATE)?;
    if !m.is_dir() || m.mode() & 0o077 != 0 {
        return Err(PRIVATE);
    }
    let lock = File::open(dir).map_err(|_| PRIVATE)?;
    let _lock =
        crate::file_lock::FileLock::acquire(lock).map_err(|_| "Library busy. Try again.")?;
    if load(path)? != before {
        return Err(STALE);
    }
    let items = rows
        .iter()
        .map(|p| json!({"name":p.name,"text":p.text}))
        .collect::<Vec<_>>();
    let data = json!({"version":1,"prompts":items}).to_string();
    glib::file_set_contents_full(
        path,
        data.as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )
    .map_err(|_| "Could not save your prompts.")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn change_moves_row_and_protects_existing_names() {
        let a = Prompt::new("One", "  first\n").unwrap();
        let b = Prompt::new(" Żółw ", "Second").unwrap();
        let both = vec![a.clone(), b.clone()];
        assert!(changed(&both, None, Some(Prompt::new("żółw", "text").unwrap())).is_err());
        let next = changed(&both, Some(1), Some(b)).unwrap();
        assert_eq!(next[0].name, "Żółw");
        assert!(next[0].matches("second"));
        assert_eq!(changed(&next, Some(0), None).unwrap(), [a]);
        assert!(Prompt::new("title", &"é".repeat(MAX)).is_err());
        assert!(Prompt::new("  ", "text").is_err());
        assert!(Prompt::new("name", " ").is_err());
    }
    #[test]
    fn writes_private_text_refuses_stale_and_damaged_files() {
        let dir = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let p = dir.join("saved.json");
        let rows = [Prompt::new("One", "  first\n").unwrap()];
        assert!(load(&p).unwrap().is_empty());
        save(&p, &[], &rows).unwrap();
        assert_eq!(p.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(load(&p).unwrap(), rows);
        assert_eq!(save(&p, &[], &[]), Err(STALE));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert_eq!(load(&link), Err(PRIVATE));
        fs::write(&p, "bad file").unwrap();
        assert_eq!(save(&p, &rows, &[]), Err(INVALID));
        assert_eq!(fs::read(&p).unwrap(), b"bad file");
        fs::remove_dir_all(dir).unwrap();
    }
}
