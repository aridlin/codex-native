//! Local draft autosave. One writer per profile, with an explicit persistent opt-out.
//! An account switch flushes the old profile before any new draft can be loaded.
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

const COUNT: usize = 256;
const SINGLE: usize = 2 * 1024 * 1024;
const TOTAL: usize = 16 * 1024 * 1024;
const RAW: u64 = 32 * 1024 * 1024;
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
    older: Vec<Record>,
    last: Vec<u8>,
}
#[derive(Clone, Copy)]
pub enum Action {
    Enable,
    Disable,
    Restore(usize),
    Delete(usize),
}
// An older text-only shelf (v1) is read as unbound Codex drafts. Only a
// verified Codex thread in this profile can restore automatically. Personal
// ChatGPT may have a different sign-in, so never guess its destination.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub web: bool,
    pub text: String,
    id: Option<String>,
    cursor: i32,
    anchor: i32,
    plan: bool,
    pub proposal: Option<String>,
    pub files: Value,
}
impl Record {
    fn valid(&self) -> bool {
        (!self.text.trim_start().is_empty() || self.proposal.is_some() || !self.files.is_null())
            && !self.text.contains('\0')
            && self
                .proposal
                .as_ref()
                .is_none_or(|s| !s.is_empty() && !s.contains('\0'))
            && self
                .id
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= 512 && !s.contains('\0'))
            && (!self.web || (self.id.is_none() && self.proposal.is_none() && !self.plan))
            && (self.files.is_null() || self.files.as_array().is_some_and(|a| !a.is_empty()))
    }
    fn source(&mut self, web: bool, id: &Option<String>) {
        self.web = web;
        if !web {
            self.id.clone_from(id);
        }
    }
}
#[derive(Default)]
struct Snapshot {
    rows: Vec<Record>,
    bytes: usize,
    issue: Option<&'static str>,
}
impl Snapshot {
    fn push(&mut self, row: Record) {
        let size = row.text.len() + row.proposal.as_ref().map_or(0, String::len);
        if !row.valid() || self.rows.len() >= COUNT || size > SINGLE || self.bytes + size > TOTAL {
            self.issue = Some(LIMIT);
            return;
        }
        self.bytes += size;
        self.rows.push(row);
    }
    fn collect(&mut self, mut row: Record, files: Result<Value>) {
        match files {
            Ok(data) => row.files = data,
            Err(e) => self.issue = Some(e),
        }
        if !row.text.trim_start().is_empty() || row.proposal.is_some() || !row.files.is_null() {
            self.push(row);
        }
    }
    fn editor(&mut self, c: &crate::Conversation, page: &ui::Page, web: &chat::Web) {
        if !Drafts::editor(c, page) {
            return;
        }
        let b = page.prompt.buffer();
        let original = page.recall.original_draft();
        if original.is_none() && b.char_count() as usize > SINGLE {
            self.issue = Some(LIMIT);
            return;
        }
        let (cursor, anchor) = if original.is_some() {
            (i32::MAX, i32::MAX)
        } else {
            (
                b.cursor_position(),
                b.iter_at_mark(&b.selection_bound()).offset(),
            )
        };
        let mut row = Record {
            text: original.unwrap_or_else(|| ui::content(&page.prompt)),
            cursor,
            anchor,
            plan: !web.active && page.plan.is_active(),
            proposal: c.proposal.clone(),
            ..Default::default()
        };
        row.source(web.active, &c.id);
        self.collect(row, page.attachments.recovery());
    }
    fn decode(raw: &[u8]) -> Result<Vec<Record>> {
        let mut v = serde_json::from_slice::<Value>(raw).map_err(|_| INVALID)?;
        let version = v["version"].as_u64().ok_or(INVALID)?;
        if !matches!(version, 1 | 2) {
            return Err(INVALID);
        }
        let rows = v["drafts"].as_array_mut().ok_or(INVALID)?;
        if rows.len() > COUNT {
            return Err(INVALID);
        }
        let mut snapshot = Self::default();
        for row in rows.drain(..) {
            let item = if version == 1 {
                Record {
                    text: row.as_str().ok_or(INVALID)?.to_owned(),
                    cursor: i32::MAX,
                    anchor: i32::MAX,
                    ..Default::default()
                }
            } else {
                serde_json::from_value(row).map_err(|_| INVALID)?
            };
            snapshot.push(item);
        }
        if snapshot.issue.is_some() {
            return Err(INVALID);
        }
        Ok(snapshot.rows)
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
            serde_json::to_vec(&json!({"version":2,"drafts":snapshot.rows})).map_err(|_| WRITE)?;
        if raw.len() as u64 > RAW {
            return Err(LIMIT);
        }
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
        if let Some(e) = snapshot.issue {
            return Err(e);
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
    pub(super) fn rows(&self) -> &[Record] {
        self.store.as_ref().map_or(&[], |s| s.older.as_slice())
    }
}

fn scope(identity: &Value) -> Option<String> {
    if !identity.is_object() {
        return None;
    }
    match identity["account"]["type"].as_str() {
        Some("chatgpt") => remote::account_key(identity),
        Some("apiKey") | None => {
            // Local and API profiles have no verified user or workspace ID.
            // Keep them separate from each other and from every cloud account.
            let home = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| glib::home_dir().join(".codex"));
            let bucket = if identity["account"]["type"] == "apiKey" {
                "api"
            } else {
                "local"
            };
            glib::compute_checksum_for_data(
                glib::ChecksumType::Sha256,
                home.as_os_str().as_encoded_bytes(),
            )
            .map(|s| format!("{bucket}-{s}"))
        }
        _ => None,
    }
}

impl Store {
    fn automatic(path: &Path) -> Result<Option<Self>> {
        if regular(&path.with_extension("off"))? {
            return Ok(None);
        }
        Self::open(path, !regular(path)?)
    }
    fn disable(&self) -> Result<()> {
        let marker = self.path.with_extension("off");
        regular(&marker)?;
        glib::file_set_contents_full(
            &marker,
            b"off\n",
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|_| WRITE)?;
        if regular(&self.path)? {
            fs::remove_file(&self.path).map_err(|_| WRITE)?;
        }
        Ok(())
    }
}
impl Client {
    pub fn load_recovery(&mut self) {
        let path = scope(&self.identity).map(|key| {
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
            .and_then(Store::automatic)
        {
            Ok(store) => recovery.store = store,
            Err(e) => recovery.issue = Some(e),
        }
        self.recovery = recovery;
        let n = self.recovery.rows().len();
        if n > 0 {
            self.ui
                .message(&format!("Saved drafts  ·  {n}  ·  Ctrl Shift D"), false);
        } else if let Some(issue) = self.recovery.issue {
            self.ui.message(issue, true);
        }
        self.schedule_recovery();
    }
    pub fn schedule_recovery(&mut self) {
        if self.recovery.enabled() && !self.recovery.pending {
            self.recovery.pending = true;
            let tx = self.active.tx.clone();
            glib::timeout_add_local_once(Duration::from_millis(450), move || {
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
            snapshot.push(row.clone());
        }
        snapshot.editor(&self.active, &self.ui.page, &self.web);
        for (c, page, web) in self.other_draft_pages() {
            snapshot.editor(c, page, web);
        }
        for (key, s) in self.drafts.0.borrow().iter() {
            if s.content() {
                let mut row = Record {
                    text: s.text.clone(),
                    cursor: s.cursor,
                    anchor: s.anchor,
                    plan: !key.web && s.plan,
                    proposal: s.proposal.clone(),
                    ..Default::default()
                };
                row.source(key.web, &key.id);
                snapshot.collect(row, s.files.recovery());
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
    // Called after the normal in-memory draft lookup, before loading history.
    pub(super) fn restore_thread_draft(&mut self) -> bool {
        if self.web.active || self.active.id.is_none() || Drafts::live(self) {
            return false;
        }
        let Some(index) = self
            .recovery
            .rows()
            .iter()
            .position(|row| !row.web && row.id == self.active.id)
        else {
            return false;
        };
        self.restore_record(index, false).is_ok()
    }
    fn restore_record(&mut self, i: usize, explicit: bool) -> Result<()> {
        let row = self.recovery.rows().get(i).ok_or(STALE)?.clone();
        let files = crate::attachments::Snapshot::recover(&row.files)?;
        if explicit {
            if !self.can_navigate() {
                return Err("Finish loading this chat first.");
            }
            if self.web.active != row.web || Drafts::live(self) || !self.ui.prompt.is_editable() {
                let previous = self.active.tx.page;
                self.tab_action(crate::tabs::Action::New);
                if self.active.tx.page == previous {
                    return Err("Open a new tab before restoring.");
                }
                self.set_product(row.web);
            }
        }
        if self.web.active != row.web || Drafts::live(self) {
            return Err(STALE);
        }
        self.ui.recall.reset();
        self.ui.plan.set_active(row.plan);
        self.proposal(row.proposal);
        replace_editor(&self.ui.prompt, &row.text, row.cursor, row.anchor);
        self.ui.attachments.restore(files);
        self.recovery.store.as_mut().ok_or(STALE)?.older.remove(i);
        if explicit {
            self.ui.dismiss_drawer();
            self.ui.preview.widget().set_visible(false);
            self.ui.prompt.grab_focus();
            self.sync();
        }
        self.schedule_recovery();
        Ok(())
    }
    fn change_recovery(&mut self, action: Action) -> Result<()> {
        let path = self.recovery.path.as_ref().ok_or(UNAVAILABLE)?;
        match action {
            Action::Enable if !self.recovery.enabled() => {
                let store = Store::open(path, !regular(path)?)?;
                let marker = path.with_extension("off");
                if regular(&marker)? {
                    fs::remove_file(marker).map_err(|_| WRITE)?;
                }
                self.recovery.store = store;
            }
            Action::Disable if self.recovery.enabled() => {
                self.recovery.store.as_ref().unwrap().disable()?;
                self.recovery = Recovery {
                    path: Some(path.clone()),
                    ..Default::default()
                };
            }
            Action::Restore(i) => self.restore_record(i, true)?,
            Action::Delete(i) if i < self.recovery.rows().len() => {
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
    fn scope_separates_local_api_and_each_verified_account() {
        let local = scope(&json!({"account":{"type":null}})).unwrap();
        let api = scope(&json!({"account":{"type":"apiKey"}})).unwrap();
        assert_ne!(local, api);
        let mut identity = json!({"account":{"type":"chatgpt"},"userId":"a","workspaceRouting":{"chatgptAccountId":"a"}});
        let first = scope(&identity).unwrap();
        identity["userId"] = json!("b");
        assert_ne!(scope(&identity).unwrap(), first);
        identity["userId"] = Value::Null;
        assert!(scope(&identity).is_none());
        assert!(scope(&Value::Null).is_none());
    }
    fn text(s: &str) -> Record {
        Record {
            text: s.into(),
            ..Default::default()
        }
    }
    #[test]
    fn both_products_and_files_survive_while_only_codex_binds_to_a_thread() {
        let temp = TestDir::new();
        let path = temp.0.join("drafts/auto.json");
        let mut store = Store::automatic(&path).unwrap().unwrap();
        let mut snapshot = Snapshot::default();
        for web in [true, false] {
            let mut r = text("  same message ");
            r.source(web, &Some("thread".into()));
            r.anchor = 2;
            snapshot.push(r);
        }
        snapshot.collect(Record::default(), Ok(json!([{"kind":"file"}])));
        let rows = snapshot.rows.clone();
        store.write(snapshot).unwrap();
        drop(store);
        let reader = Store::automatic(&path).unwrap().unwrap();
        assert_eq!(reader.older, rows);
        assert!(reader.older[0].id.is_none());
        assert_eq!(reader.older[1].id.as_deref(), Some("thread"));
        reader.disable().unwrap();
        drop(reader);
        assert!(!path.exists());
        assert!(Store::automatic(&path).unwrap().is_none());
    }
    #[test]
    fn v1_text_is_unbound_preserving_whitespace() {
        let raw = json!({"version":1,"drafts":["   hello\n"]}).to_string();
        let records = Snapshot::decode(raw.as_bytes()).unwrap();
        assert_eq!(records[0].text, "   hello\n");
        assert!(!records[0].web);
        assert_eq!(records[0].id, None);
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
    fn explicit_create_and_locked_account_use_private_atomic_files() {
        let temp = TestDir::new();
        let path = temp.0.join("drafts/first.json");
        assert!(Store::open(&path, false).unwrap().is_none());
        assert!(!path.parent().unwrap().exists());
        let mut writer = Store::open(&path, true).unwrap().unwrap();
        let mut snap = Snapshot::default();
        snap.push(text("  First line\nżółw  "));
        snap.push(text("Another chat"));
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
        assert_eq!(
            reader.older,
            [text("  First line\nżółw  "), text("Another chat")]
        );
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
        s.push(text("  "));
        s.push(text(&"🪴".repeat(SINGLE / 4 + 1)));
        s.push(text("valid"));
        assert!(s.issue.is_some());
        assert_eq!(s.rows, [text("valid")]);
        let full = "a".repeat(SINGLE);
        let mut max = Snapshot::default();
        for _ in 0..TOTAL / SINGLE {
            max.push(text(&full));
        }
        assert!(max.issue.is_none());
        max.push(text("x"));
        assert!(max.issue.is_some());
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
