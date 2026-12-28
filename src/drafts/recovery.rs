//! Optional Codex text recovery. The private snapshot itself is the opt-in.
//! Never record titles, thread IDs, paths, attachments or web conversations.
//! Recovery always lands in a shelf, never implicitly in a new chat.
use super::{Drafts, replace_editor};
use crate::{Client, Event, chat, emit, remote, ui};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const COUNT: usize = 64;
const SINGLE: usize = 256 * 1024;
const TOTAL: usize = 2 * 1024 * 1024;
const RAW: u64 = 6 * TOTAL as u64 + 4096;
const UNAVAILABLE: &str = "Recovery needs a verified ChatGPT account and workspace.";
const PRIVATE: &str = "Cannot open a private draft file. Check your state folder.";
const BUSY: &str = "Another window has this account’s recovery file open.";
const INVALID: &str = "Unrecognized recovery file. Left it unchanged.";
const WRITE: &str = "Could not update recovery. An older copy may remain.";
const LIMIT: &str = "Some drafts are too large to recover. Save a separate copy.";
const STALE: &str = "Reopen Drafts before changing recovery.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub struct Recovery {
    path: Option<PathBuf>,
    store: Option<Store>,
    pub issue: Option<&'static str>,
    pending: bool,
}
struct Store {
    path: PathBuf,
    _lock: crate::file_lock::FileLock,
    older: Vec<String>,
    last: Vec<u8>,
}
#[derive(Clone, Copy)]
pub enum Action {
    Enable,
    Disable,
    Restore(usize),
    Delete(usize),
}
#[derive(Default)]
struct Snapshot {
    texts: Vec<String>,
    bytes: usize,
    skipped: bool,
}
// Filter before reading any editor content, including detached windows.
fn codex_editors<'a, T>(
    pages: impl Iterator<Item = (T, &'a chat::Web)>,
) -> impl Iterator<Item = T> {
    pages.filter_map(|(page, web)| (!web.active).then_some(page))
}
impl Snapshot {
    fn push(&mut self, text: &str) {
        if text.is_empty() || text.trim().is_empty() {
            return;
        }
        if self.texts.len() >= COUNT
            || text.len() > SINGLE
            || self.bytes + text.len() > TOTAL
            || text.contains('\0')
        {
            self.skipped = true;
            return;
        }
        self.bytes += text.len();
        self.texts.push(text.to_owned());
    }
    fn editor(&mut self, page: &ui::Page) {
        if let Some(text) = page.recall.original_draft() {
            self.push(&text);
        } else if page.prompt.buffer().char_count() as usize > SINGLE {
            self.skipped = true;
        } else {
            self.push(&ui::content(&page.prompt));
        }
    }
    fn decode(raw: &[u8]) -> Result<Vec<String>> {
        let v = serde_json::from_slice::<Value>(raw).map_err(|_| INVALID)?;
        if v["version"] != 1 {
            return Err(INVALID);
        }
        let mut snapshot = Self::default();
        let rows = v["drafts"].as_array().ok_or(INVALID)?;
        for row in rows {
            snapshot.push(row.as_str().ok_or(INVALID)?);
        }
        if snapshot.skipped || snapshot.texts.len() != rows.len() {
            return Err(INVALID);
        }
        Ok(snapshot.texts)
    }
}

fn regular(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0 => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(PRIVATE),
    }
}
impl Store {
    fn open(path: &Path, enable: bool) -> Result<Option<Self>> {
        if !regular(path)? && !enable {
            return Ok(None);
        }
        let dir = path.parent().ok_or(PRIVATE)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| PRIVATE)?;
        let meta = dir.symlink_metadata().map_err(|_| PRIVATE)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 {
            return Err(PRIVATE);
        }
        // Serialize all access to this snapshot across NON_UNIQUE instances.
        let lock_path = path.with_extension("lock");
        regular(&lock_path)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)
            .map_err(|_| PRIVATE)?;
        let lock = crate::file_lock::FileLock::acquire(lock).map_err(|_| BUSY)?;
        let mut last = vec![];
        let older = if regular(path)? {
            if enable {
                return Err(STALE);
            }
            File::open(path)
                .map_err(|_| PRIVATE)?
                .take(RAW + 1)
                .read_to_end(&mut last)
                .map_err(|_| PRIVATE)?;
            if last.len() as u64 > RAW {
                return Err(INVALID);
            }
            Snapshot::decode(&last)?
        } else if enable {
            vec![]
        } else {
            return Ok(None);
        };
        Ok(Some(Self {
            path: path.into(),
            _lock: lock,
            older,
            last,
        }))
    }
    fn write(&mut self, snapshot: Snapshot) -> Result<()> {
        let raw =
            serde_json::to_vec(&json!({"version":1,"drafts":snapshot.texts})).map_err(|_| WRITE)?;
        if regular(&self.path)? == self.last.is_empty() {
            return Err(WRITE);
        }
        if self.last != raw {
            glib::file_set_contents_full(
                &self.path,
                &raw,
                glib::FileSetContentsFlags::CONSISTENT,
                0o600,
            )
            .map_err(|_| WRITE)?;
            self.last = raw;
        }
        if snapshot.skipped {
            return Err(LIMIT);
        }
        Ok(())
    }
}
impl Recovery {
    pub fn enabled(&self) -> bool {
        self.store.is_some()
    }
    pub fn available(&self) -> bool {
        self.path.is_some() && (self.enabled() || self.issue.is_none())
    }
    pub fn rows(&self) -> &[String] {
        self.store.as_ref().map_or(&[], |s| s.older.as_slice())
    }
}

impl Client {
    pub fn load_recovery(&mut self) {
        let path = remote::account_key(&self.identity).map(|key| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| glib::home_dir().join(".local/state"))
                .join("codex-native/drafts")
                .join(format!("{key}.json"))
        });
        if path == self.recovery.path && self.recovery.enabled() {
            return;
        }
        let mut recovery = Recovery {
            path,
            ..Default::default()
        };
        match recovery
            .path
            .as_deref()
            .ok_or(UNAVAILABLE)
            .and_then(|path| Store::open(path, false))
        {
            Ok(store) => recovery.store = store,
            Err(e) => recovery.issue = Some(e),
        }
        self.recovery = recovery;
        let n = self.recovery.rows().len();
        if n > 0 {
            self.ui.message(
                &format!("Recovered draft text  ·  {n}  ·  Ctrl Shift D"),
                false,
            );
        } else if self.recovery.issue == Some(BUSY) {
            self.ui.message(BUSY, true);
        }
    }
    pub fn schedule_recovery(&mut self) {
        if self.recovery.enabled() && !self.recovery.pending {
            self.recovery.pending = true;
            let tx = self.active.tx.clone();
            glib::timeout_add_local_once(Duration::from_millis(650), move || {
                emit(&tx, Event::Autosave)
            });
        }
    }
    pub fn flush_recovery(&mut self) {
        self.recovery.pending = false;
        if !self.foreground || !self.recovery.enabled() {
            return;
        }
        let mut snapshot = Snapshot::default();
        for row in self.recovery.rows() {
            snapshot.push(row);
        }
        let visible = std::iter::once((&self.ui.page, &self.web));
        let others = self.other_draft_pages().map(|(_, page, web)| (page, web));
        for page in codex_editors(visible.chain(others)) {
            snapshot.editor(page);
        }
        for (key, s) in self.drafts.0.borrow().iter() {
            if !key.web {
                snapshot.push(&s.text);
            }
        }
        let issue = self.recovery.store.as_mut().unwrap().write(snapshot).err();
        if let Some(e) = issue
            && self.recovery.issue != issue
        {
            self.ui.message(e, true);
        }
        self.recovery.issue = issue;
    }
    fn change_recovery(&mut self, action: Action) -> Result<()> {
        let path = self.recovery.path.as_ref().ok_or(UNAVAILABLE)?;
        match action {
            Action::Enable if !self.recovery.enabled() => {
                self.recovery.store = Store::open(path, true)?;
            }
            Action::Disable if self.recovery.enabled() => {
                if regular(path)? {
                    fs::remove_file(path).map_err(|_| WRITE)?;
                }
                self.recovery = Recovery {
                    path: Some(path.clone()),
                    ..Default::default()
                };
            }
            Action::Delete(i) | Action::Restore(i) if i < self.recovery.rows().len() => {
                if matches!(action, Action::Restore(_)) {
                    if self.web.active
                        || Drafts::live(self)
                        || !self.ui.prompt.is_editable()
                        || !self.can_navigate()
                    {
                        return Err("Open an empty Codex composer before restoring text.");
                    }
                    let text = &self.recovery.rows()[i];
                    replace_editor(&self.ui.prompt, text, i32::MAX, i32::MAX);
                    self.ui.dismiss_drawer();
                    self.ui.preview.widget().set_visible(false);
                    self.ui.prompt.grab_focus();
                }
                self.recovery.store.as_mut().unwrap().older.remove(i);
            }
            _ => return Err(STALE),
        }
        self.flush_recovery();
        Ok(())
    }
    pub fn recovery_action(&mut self, login: u64, action: Action) {
        if login != self.login || !self.foreground {
            return;
        }
        if let Err(e) = self.change_recovery(action) {
            self.ui.message(e, true);
            return;
        }
        if !matches!(action, Action::Restore(_)) {
            self.show_drafts();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn recovery_excludes_chatgpt_even_in_hidden_or_detached_tabs() {
        let native = chat::Web::default();
        let mut web = chat::Web::default();
        web.active = true;
        let visible = std::iter::once(("main", &native));
        let others = [("hidden", &web), ("second", &native), ("detached", &web)];
        let included = codex_editors(visible.chain(others)).collect::<Vec<_>>();
        assert_eq!(included, ["main", "second"]);
    }

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(glib::uuid_string_random().as_str());
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn absence_is_opt_out_and_locked_account_uses_private_atomic_files() {
        let temp = TestDir::new();
        let path = temp.0.join("drafts/first.json");
        assert!(Store::open(&path, false).unwrap().is_none());
        assert!(!path.parent().unwrap().exists());
        let mut writer = Store::open(&path, true).unwrap().unwrap();
        let mut snap = Snapshot::default();
        snap.push("  First line\nżółw  ");
        snap.push("Another chat");
        writer.write(snap).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            path.parent().unwrap().metadata().unwrap().mode() & 0o777,
            0o700
        );
        assert!(matches!(Store::open(&path, false), Err(BUSY)));
        assert!(
            Store::open(&path.with_file_name("other.json"), false)
                .unwrap()
                .is_none()
        );
        // Hold a duplicate just as a newly forked subprocess would.
        let inherited = writer._lock.duplicate();
        drop(writer);
        assert!(matches!(Store::open(&path, true), Err(STALE)));
        let mut reader = Store::open(&path, false).unwrap().unwrap();
        drop(inherited);
        assert_eq!(reader.older, ["  First line\nżółw  ", "Another chat"]);
        reader.write(Snapshot::default()).unwrap();
        drop(reader);
        assert!(Store::open(&path, false).unwrap().unwrap().older.is_empty());
    }
    #[test]
    fn unknown_and_linked_data_are_not_read_or_replaced() {
        let temp = TestDir::new();
        let path = temp.0.join("example.json");
        let target = temp.0.join("original.json");
        glib::file_set_contents_full(
            &target,
            b"wrong version",
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .unwrap();
        assert!(matches!(Store::open(&target, false), Err(INVALID)));
        symlink(&target, &path).unwrap();
        for enable in [false, true] {
            assert!(matches!(Store::open(&path, enable), Err(PRIVATE)));
        }
        assert_eq!(fs::read(&target).unwrap(), b"wrong version");
    }
    #[test]
    fn bounded_recovery_does_not_truncate_utf8_or_silently_accept_malformed_data() {
        let mut s = Snapshot::default();
        s.push("  ");
        s.push(&"🪴".repeat(SINGLE / 4 + 1));
        s.push("valid");
        assert!(s.skipped);
        assert_eq!(s.texts, ["valid"]);
        let full = "a".repeat(SINGLE);
        let mut max = Snapshot::default();
        for _ in 0..TOTAL / SINGLE {
            max.push(&full);
        }
        assert!(!max.skipped);
        max.push("x");
        assert!(max.skipped);
        for rows in [
            json!([null]),
            json!([""]),
            json!(["bad\0text"]),
            json!(vec!["x"; COUNT + 1]),
        ] {
            let raw = json!({"version":1,"drafts":rows}).to_string();
            assert!(Snapshot::decode(raw.as_bytes()).is_err());
        }
    }
}
