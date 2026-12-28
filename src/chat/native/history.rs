//! Completed text turns for an explicitly selected, verified plan registration.
//! No imports, browser data, credentials, drafts or partial streams enter this store.
use crate::file_lock::{FileLock, read_private};
use gtk::glib;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_FILE: u64 = 10 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_CHATS: usize = 512;
pub(super) const BUSY: &str =
    "Local history unavailable or open in another window. This session is temporary.";
pub(super) const SKIPPED: &str =
    "Some local chats could not be loaded. Their files were left untouched.";
pub(super) const UNSAVED: &str = "Reply in memory only. Local history is full, unavailable or changed. Export this chat before leaving.";

fn hash(bytes: &[u8]) -> String {
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, bytes)
        .expect("SHA256")
        .to_string()
}

pub(super) fn scope(host: &str, client: &str, sub: &str) -> String {
    hash(format!("plan-v1\0{host}\0{client}\0{sub}").as_bytes())
}

fn uuid(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|s| glib::uuid_string_is_valid(s) && s.len() == 36)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    role: String,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Chat {
    version: u32,
    account: String,
    pub id: String,
    pub parent: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    updated: i64,
    messages: Vec<Line>,
}
impl Chat {
    fn valid(&self, account: &str, id: &str) -> bool {
        self.version == 1
            && self.account == account
            && self.id == id
            && uuid(id, "plan-")
            && uuid(&self.parent, "reply-")
            && self.updated > 0
            && !self.model.is_empty()
            && self.model.len() <= 160
            && self.effort.as_ref().is_none_or(|s| {
                !s.is_empty()
                    && s.len() <= 40
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
            && !self.model.chars().any(char::is_control)
            && (2..=2002).contains(&self.messages.len())
            && self.messages.len().is_multiple_of(2)
            && self.messages.iter().enumerate().all(|(i, m)| {
                m.role == if i % 2 == 0 { "user" } else { "assistant" }
                    && (m.files.is_empty()
                        || (i % 2 == 0
                            && m.files.len() <= 10
                            && m.files.iter().all(|s| {
                                !s.is_empty()
                                    && s.len() <= 255
                                    && s.trim() == s
                                    && !s.contains(['/', '\\'])
                                    && !s.chars().any(char::is_control)
                            })))
                    && !m.text.is_empty()
                    && !m.text.contains('\0')
            })
    }
    pub fn row(self) -> Value {
        let name = self.messages[0]
            .text
            .trim()
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(110)
            .collect::<String>();
        json!({"id":self.id,"name":name,"updatedAt":self.updated,"messages":self.messages})
    }
}
pub(super) struct History {
    _lock: FileLock,
    directory: PathBuf,
    account: String,
    known: HashMap<String, (String, u64)>,
}
pub(super) struct Loaded {
    pub storage: Option<History>,
    pub chats: Vec<Chat>,
    pub warning: Option<&'static str>,
}
impl Loaded {
    pub fn temporary() -> Self {
        Self {
            storage: None,
            chats: Vec::new(),
            warning: None,
        }
    }
    pub fn open(account: &str) -> Self {
        let root = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("codex-native/chat-plan");
        History::load(&root, account).unwrap_or_else(|| Self {
            warning: Some(BUSY),
            ..Self::temporary()
        })
    }
}
impl History {
    // One writer per registration. The scan happens on the sign-in worker.
    fn load(root: &Path, account: &str) -> Option<Loaded> {
        if account.len() != 64 || !account.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let directory = root.join(account);
        let lock = FileLock::private_parent(&directory.join("history")).ok()?;
        let mut store = Self {
            _lock: lock,
            account: account.to_string(),
            directory,
            known: HashMap::new(),
        };
        let mut loaded = Loaded::temporary();
        let mut remaining = MAX_TOTAL;
        for (index, entry) in fs::read_dir(&store.directory).ok()?.enumerate() {
            if index >= MAX_CHATS * 2 {
                loaded.warning = Some(SKIPPED);
                break;
            }
            let path = entry.ok()?.path();
            if path.extension().and_then(|v| v.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|v| v.to_str())
                .filter(|v| uuid(v, "plan-"))
            else {
                continue;
            };
            if loaded.chats.len() >= MAX_CHATS || remaining == 0 {
                loaded.warning = Some(SKIPPED);
                break;
            }
            let Ok(Some(bytes)) = read_private(&path, MAX_FILE.min(remaining)) else {
                loaded.warning = Some(SKIPPED);
                continue;
            };
            remaining -= bytes.len() as u64;
            let Some(chat) = serde_json::from_slice::<Chat>(&bytes)
                .ok()
                .filter(|c| c.valid(account, id))
            else {
                loaded.warning = Some(SKIPPED);
                continue;
            };
            store
                .known
                .insert(id.into(), (hash(&bytes), bytes.len() as u64));
            loaded.chats.push(chat);
        }
        loaded
            .chats
            .sort_unstable_by_key(|r| std::cmp::Reverse(r.updated));
        loaded.storage = Some(store);
        Some(loaded)
    }
    fn checked(&self, id: &str) -> Option<PathBuf> {
        if !uuid(id, "plan-") {
            return None;
        }
        let path = self.directory.join(format!("{id}.json"));
        let old = read_private(&path, MAX_FILE).ok()?;
        if old.as_deref().map(hash) != self.known.get(id).map(|k| k.0.clone()) {
            return None;
        }
        Some(path)
    }
    pub fn remove(&mut self, id: &str) -> Option<()> {
        let path = self.checked(id)?;
        if self.known.contains_key(id) {
            fs::remove_file(path).ok()?;
            self.known.remove(id);
        }
        Some(())
    }
    pub fn save(
        &mut self,
        id: &str,
        parent: &str,
        choice: &super::Preference,
        row: &Value,
    ) -> Option<()> {
        if self.known.len() >= MAX_CHATS && !self.known.contains_key(id) {
            return None;
        }
        let path = self.checked(id)?;
        let chat = Chat {
            version: 1,
            account: self.account.clone(),
            id: id.into(),
            parent: parent.into(),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            updated: row["updatedAt"].as_i64()?,
            messages: serde_json::from_value(row["messages"].clone()).ok()?,
        };
        if !chat.valid(&self.account, id) {
            return None;
        }
        let data = serde_json::to_vec(&chat).ok()?;
        let size = data.len() as u64;
        let other = self
            .known
            .iter()
            .filter(|(k, _)| k.as_str() != id)
            .map(|(_, v)| v.1)
            .sum::<u64>();
        if size > MAX_FILE || other + size > MAX_TOTAL {
            return None;
        }
        glib::file_set_contents_full(&path, &data, glib::FileSetContentsFlags::CONSISTENT, 0o600)
            .ok()?;
        self.known.insert(id.into(), (hash(&data), size));
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};
    struct Profile(PathBuf);
    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn profile() -> Profile {
        Profile(std::env::temp_dir().join(format!("chat-test-{}", glib::uuid_string_random())))
    }
    fn demo() -> super::super::Preference {
        super::super::Preference {
            model: "demo".into(),
            effort: None,
        }
    }
    fn row() -> Value {
        json!({"updatedAt":100,"messages":[{"role":"user","text":"Which tree?"},{"role":"assistant","text":"A willow."}],"temporary":"never serialize this"})
    }
    fn ids() -> (String, String) {
        (
            format!("plan-{}", glib::uuid_string_random()),
            format!("reply-{}", glib::uuid_string_random()),
        )
    }
    #[test]
    fn private_and_scoped_by_verified_identity_and_registration() {
        let root = profile();
        let key = scope("install", "registered", "one");
        let (id, parent) = ids();
        let mut store = History::load(&root.0, &key).unwrap().storage.unwrap();
        store.save(&id, &parent, &demo(), &row()).unwrap();
        let file = store.checked(&id).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(store.directory.metadata().unwrap().mode() & 0o777, 0o700);
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("never serialize") && !text.contains("registered"));
        assert!(History::load(&root.0, &key).is_none());
        for other in [
            scope("install", "registered", "two"),
            scope("install", "different", "one"),
            scope("other", "registered", "one"),
        ] {
            let loaded = History::load(&root.0, &other).unwrap();
            assert!(loaded.chats.is_empty());
            fs::copy(
                &file,
                loaded
                    .storage
                    .unwrap()
                    .directory
                    .join(file.file_name().unwrap()),
            )
            .unwrap();
            let invalid = History::load(&root.0, &other).unwrap();
            assert!(invalid.chats.is_empty() && invalid.warning.is_some());
        }
        drop(store);
        let mut loaded = History::load(&root.0, &key).unwrap();
        let chat = loaded.chats.pop().unwrap();
        assert_eq!(chat.parent, parent);
        assert_eq!(chat.model, "demo");
        assert!(!text.contains("\"effort\""));
        assert_eq!(chat.effort, None);
        assert_eq!(chat.row()["messages"], row()["messages"]);
        loaded.storage.as_mut().unwrap().remove(&id).unwrap();
        assert!(!file.exists());
    }
    #[test]
    fn only_display_names_on_user_turns_survive_reload() {
        let root = profile();
        let key = scope("install", "test", "sample");
        let (id, parent) = ids();
        let mut store = History::load(&root.0, &key).unwrap().storage.unwrap();
        let mut record = row();
        record["messages"][0]["files"] = json!(["leaf.pdf", "Pasted image.png"]);
        store.save(&id, &parent, &demo(), &record).unwrap();
        for (i, name) in [(0, "/private/data"), (0, "bad\nname"), (1, "leaf.pdf")] {
            let mut bad = record.clone();
            bad["messages"][i]["files"] = json!([name]);
            assert!(store.save(&id, &parent, &demo(), &bad).is_none());
        }
        drop(store);
        let saved = History::load(&root.0, &key).unwrap().chats.pop().unwrap();
        assert_eq!(saved.row()["messages"], record["messages"]);
    }
    #[test]
    fn malformed_partial_or_changed_data_cannot_replace_a_completed_chat() {
        let root = profile();
        let key = scope("install", "test", "sample");
        let (id, parent) = ids();
        let mut store = History::load(&root.0, &key).unwrap().storage.unwrap();
        store.save(&id, &parent, &demo(), &row()).unwrap();
        let file = store.checked(&id).unwrap();
        let old = fs::read(&file).unwrap();
        let mut malformed = row();
        malformed["messages"][1]["role"] = json!("system");
        assert!(store.save(&id, &parent, &demo(), &malformed).is_none());
        malformed["messages"].as_array_mut().unwrap().pop();
        assert!(store.save(&id, &parent, &demo(), &malformed).is_none());
        assert_eq!(fs::read(&file).unwrap(), old);
        fs::write(&file, b"external change").unwrap();
        assert!(store.save(&id, &parent, &demo(), &row()).is_none());
        assert!(store.remove(&id).is_none());
        assert!(store.remove("../outside").is_none());
        assert_eq!(fs::read(&file).unwrap(), b"external change");
        let (other, _) = ids();
        symlink(&file, store.directory.join(format!("{other}.json"))).unwrap();
        assert!(store.save(&other, &parent, &demo(), &row()).is_none());
        drop(store);
        let loaded = History::load(&root.0, &key).unwrap();
        assert!(loaded.chats.is_empty() && loaded.warning.is_some());
    }
}
