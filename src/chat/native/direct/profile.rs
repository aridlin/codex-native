//! Personalization for this authenticated registration only. Nothing here is
//! populated by a model, a project, imported conversations or the website.
mod editor;
use super::*;
pub use editor::Edit;
use native_chat::plan::{MAX_NOTE_BYTES, Options};
use std::path::PathBuf;

const GENERAL: &str = "Be a helpful general-purpose conversational assistant. Match the user's language and tone. Answer the actual question directly, using as much detail as the task needs. For everyday conversation, respond naturally. For a complex problem, explain the key assumptions and give concrete next steps. Ask a clarifying question only when the answer materially depends on it.\n\nUse personal context only when relevant. Treat old preferences as revisable. Be candid about uncertainty and distinguish working examples from actions you have actually taken. You can read the conversation and current attachments. You have no live web, computer controls or access to other chats in this mode.";
const STORE_ERROR: &str = "Could not read the private profile. Check the file and its permissions.";
const CONFLICT: &str =
    "Profile changed in another window. Open Profile to review it before sending.";
const MAX_FILE: u64 = 512 * 1024;
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    instructions: String,
    memory: String,
    enabled: bool,
}
impl Default for Notes {
    fn default() -> Self {
        Self {
            instructions: GENERAL.into(),
            memory: String::new(),
            enabled: false,
        }
    }
}
impl Notes {
    fn valid(&self) -> bool {
        [&self.instructions, &self.memory]
            .into_iter()
            .all(|s| s.len() <= MAX_NOTE_BYTES && !s.contains('\0'))
    }
    pub fn using_memory(&self) -> bool {
        self.enabled && !self.memory.trim().is_empty()
    }
    pub fn options<'a>(&'a self, effort: Option<&'a str>) -> Options<'a> {
        Options {
            effort,
            instructions: &self.instructions,
            memory: if self.using_memory() {
                &self.memory
            } else {
                ""
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    account: String,
    notes: Notes,
}
pub struct Profile {
    path: PathBuf,
    account: String,
    saved: Option<Notes>,
    current: Notes,
}
type Result<T> = std::result::Result<T, &'static str>;
impl Profile {
    pub fn load(scope: &str) -> Self {
        Self::at(
            glib::user_config_dir().join("codex-native/chat-plan/profiles"),
            scope,
        )
    }
    fn at(root: PathBuf, scope: &str) -> Self {
        let mut profile = Self {
            path: root.join(scope).join("profile.json"),
            account: scope.into(),
            saved: None,
            current: Notes::default(),
        };
        if let Ok(Some(notes)) = profile.read() {
            profile.saved = Some(notes.clone());
            profile.current = notes;
        }
        profile
    }
    fn read(&self) -> Result<Option<Notes>> {
        let Some(data) = read_private(&self.path, MAX_FILE).map_err(|_| STORE_ERROR)? else {
            return Ok(None);
        };
        let record: Record = serde_json::from_slice(&data).map_err(|_| STORE_ERROR)?;
        if record.account != self.account || !record.notes.valid() {
            return Err(STORE_ERROR);
        }
        Ok(Some(record.notes))
    }
    pub fn uses_memory(&self) -> bool {
        self.current.using_memory()
    }
    pub fn snapshot(&self) -> Result<Notes> {
        if self.read()? != self.saved {
            return Err(CONFLICT);
        }
        Ok(self.current.clone())
    }
    fn apply(&mut self, notes: Notes, remember: bool, reviewed: Option<&Notes>) -> Result<()> {
        if !notes.valid() {
            return Err("Use at most 32 KiB in each field.");
        }
        let failure = "Could not update the private profile. Your previous settings remain active.";
        let _lock = FileLock::private_parent(&self.path).map_err(|_| failure)?;
        if self.read()?.as_ref() != reviewed {
            return Err(CONFLICT);
        }
        if remember {
            let record = Record {
                account: self.account.clone(),
                notes: notes.clone(),
            };
            let bytes = serde_json::to_vec(&record).map_err(|_| failure)?;
            glib::file_set_contents_full(
                &self.path,
                &bytes,
                glib::FileSetContentsFlags::CONSISTENT,
                0o600,
            )
            .map_err(|_| failure)?;
        } else if reviewed.is_some() {
            std::fs::remove_file(&self.path).map_err(|_| failure)?;
        }
        self.saved = remember.then(|| notes.clone());
        self.current = notes;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt};
    #[test]
    fn memory_requires_consent_and_can_be_paused_without_loss() {
        let mut custom = Notes {
            memory: "Use kilometres.".into(),
            ..Default::default()
        };
        assert!(custom.options(None).memory.is_empty());
        custom.enabled = true;
        assert_eq!(custom.options(None).memory, custom.memory);
        custom.enabled = false;
        assert!(custom.options(None).memory.is_empty());
        assert!(!custom.memory.is_empty());
        assert!(
            Notes::default()
                .options(None)
                .instructions
                .contains("general-purpose")
        );
    }
    #[test]
    fn opt_in_storage_rejects_cross_account_copies_and_stale_sends() {
        let root = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let mut a = Profile::at(root.clone(), "one");
        let custom = Notes {
            instructions: "Write clearly.".into(),
            memory: "I like owls.".into(),
            enabled: true,
        };
        a.apply(custom.clone(), false, None).unwrap();
        assert!(!a.path.exists());
        assert!(Profile::at(root.clone(), "one").current == Notes::default());
        a.apply(custom.clone(), true, None).unwrap();
        assert_eq!(fs::metadata(&a.path).unwrap().mode() & 0o777, 0o600);
        let b = Profile::at(root.clone(), "two");
        assert!(b.current == Notes::default());
        fs::create_dir_all(b.path.parent().unwrap()).unwrap();
        fs::copy(&a.path, &b.path).unwrap();
        assert!(b.snapshot().is_err());
        let mut other = Profile::at(root.clone(), "one");
        assert!(other.snapshot().unwrap() == custom);
        other.apply(Notes::default(), false, Some(&custom)).unwrap();
        assert!(!a.path.exists());
        assert!(a.snapshot().is_err());
        assert!(a.apply(custom.clone(), true, Some(&custom)).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
