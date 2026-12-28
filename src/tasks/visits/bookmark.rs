//! An optional single destination for Back. This file is the opt-in. The
//! window still starts at New chat. Opening a conversation always requires
//! navigation and the same account-scoped lookup as any other visit.
use super::{Chat, Client, Position, Visit, inbox};
use crate::remote;
use gtk::glib;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const ERROR: &str = "Could not update Last chat. Check access to your state folder.";

#[derive(Default)]
pub(super) struct Bookmark {
    path: Option<PathBuf>,
    enabled: bool,
}

impl Position {
    fn decode(value: &Value) -> Option<Self> {
        let key = value["row"].as_str()?;
        let hash = key.strip_prefix("message-")?;
        let height = value["height"].as_f64()?;
        let offset = value["offset"].as_f64()?;
        if hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || !(1.0..=1e8).contains(&height)
            || !(-1e6..height).contains(&offset)
        {
            return None;
        }
        Some(Self {
            key: key.to_owned(),
            height,
            offset,
        })
    }
}
impl Visit {
    fn native(&self) -> Option<&str> {
        self.chat
            .id
            .as_deref()
            .filter(|id| !self.chat.web && inbox::valid_id(id))
    }
    fn encode(&self) -> Option<Value> {
        let id = self.native()?;
        let position = self
            .position
            .as_ref()
            .map(|pos| json!({"row":pos.key,"height":pos.height,"offset":pos.offset}));
        Some(json!({"thread":id,"position":position}))
    }
    fn decode(value: &Value) -> Option<Self> {
        let id = value["thread"].as_str().filter(|s| inbox::valid_id(s))?;
        Some(Self {
            chat: Chat {
                web: false,
                id: Some(id.to_owned()),
            },
            position: Position::decode(&value["position"]),
        })
    }
}

fn read(path: &Path) -> Result<Option<Value>, ()> {
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > 4096 {
        return Err(());
    }
    let data: Value = serde_json::from_reader(file.take(4097)).map_err(|_| ())?;
    (data["version"] == 1).then_some(Some(data)).ok_or(())
}

enum Change<'a> {
    Enable,
    Disable,
    Remember(&'a Visit),
    Archived(&'a str),
}

fn update(path: &Path, change: Change<'_>) -> Result<(), ()> {
    let dir = path.parent().ok_or(())?;
    if matches!(change, Change::Enable) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|_| ())?;
    }
    // Serialize the read and replacement across windows. A window that
    // closed after another disabled the setting must not recreate its file.
    let lock = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)
        .map_err(|_| ())?;
    if lock.metadata().map_err(|_| ())?.mode() & 0o077 != 0 {
        return Err(());
    }
    let _lock = crate::file_lock::FileLock::acquire(lock).map_err(|_| ())?;
    let old = read(path)?;
    let next = match change {
        Change::Enable if old.is_none() => Value::Null,
        Change::Disable if old.is_some() => return fs::remove_file(path).map_err(|_| ()),
        Change::Remember(v) if old.is_some() => v.encode().ok_or(())?,
        Change::Archived(id) if old.as_ref().is_some_and(|v| v["last"]["thread"] == id) => {
            Value::Null
        }
        _ => return Ok(()),
    };
    let encoded = json!({"version":1,"last":next}).to_string();
    glib::file_set_contents_full(
        path,
        encoded.as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )
    .map_err(|_| ())
}

impl Client {
    pub fn load_bookmark(&mut self) {
        let path = remote::account_key(&self.identity).map(|key| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| glib::home_dir().join(".local/state"))
                .join("codex-native/last-chat")
                .join(format!("{key}.json"))
        });
        let visits = &mut self.tasks.visits;
        if path == visits.bookmark.path {
            return;
        }
        let snapshot = path.as_deref().map(read).transpose();
        if snapshot.is_err() {
            self.ui.message(
                "Could not load Last chat. Left the saved file unchanged.",
                true,
            );
        }
        let data = snapshot.ok().flatten().flatten();
        visits.saved = data.as_ref().and_then(|v| Visit::decode(&v["last"]));
        visits.bookmark = Bookmark {
            path,
            enabled: data.is_some(),
        };
    }

    pub(super) fn sync_bookmark(&self) {
        let b = &self.tasks.visits.bookmark;
        self.ui
            .workspaces
            .set_remember(self.login, b.path.is_some().then_some(b.enabled));
    }

    pub fn remember_chat(&mut self, login: u64, on: bool) {
        let visits = &mut self.tasks.visits;
        let b = &mut visits.bookmark;
        let Some(file) = b.path.as_deref().filter(|_| login == self.login) else {
            self.ui.message(
                "Account changed. Reopen Settings to change Last chat.",
                true,
            );
            return;
        };
        if update(file, if on { Change::Enable } else { Change::Disable }).is_err() {
            self.ui.message(ERROR, true);
            return;
        }
        b.enabled = on;
        if !on {
            visits.saved = None;
        }
        self.sync_visits();
    }
    pub fn save_bookmark(&self) {
        let visits = &self.tasks.visits;
        let b = &visits.bookmark;
        if !self.foreground || !b.enabled {
            return;
        }
        let current = self.departure();
        if let Some(file) = &b.path
            && let Some(place) = std::iter::once(&current)
                .chain(visits.back.iter().rev())
                .find(|v| v.native().is_some())
            && update(file, Change::Remember(place)).is_err()
        {
            eprintln!("{ERROR}");
        }
    }
    pub(super) fn forget_bookmark(&mut self, id: &str) {
        let visits = &mut self.tasks.visits;
        if visits.saved.as_ref().and_then(Visit::native) == Some(id) {
            visits.saved = None;
        }
        let b = &visits.bookmark;
        if b.enabled
            && let Some(file) = &b.path
            && update(file, Change::Archived(id)).is_err()
        {
            self.ui.message(ERROR, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::message_key;

    fn sample() -> Visit {
        Visit {
            chat: Chat {
                web: false,
                id: Some("demo_thread-1".into()),
            },
            position: Some(Position {
                key: message_key("private-turn", "private-item").unwrap(),
                offset: 42.25,
                height: 112.5,
            }),
        }
    }

    #[test]
    fn only_a_valid_native_thread_and_opaque_row_survive() {
        let mut v = sample();
        let data = v.encode().unwrap();
        assert!(!data.to_string().contains("private"));
        let restored = Visit::decode(&data).unwrap();
        assert_eq!(restored.chat, v.chat);
        let pos = restored.position.unwrap();
        assert_eq!(pos.key, v.position.as_ref().unwrap().key);
        assert_eq!(pos.top(0., 225.), 84.5);
        v.chat.web = true;
        assert!(v.encode().is_none());
        v.chat.web = false;
        v.chat.id = None;
        assert!(v.encode().is_none());
        assert!(Visit::decode(&json!({"thread":"../draft"})).is_none());
        let mut data = data;
        data["position"]["height"] = json!(0);
        assert!(Visit::decode(&data).unwrap().position.is_none());
        data["position"]["height"] = json!(100);
        data["position"]["row"] = json!("free text");
        assert!(Visit::decode(&data).unwrap().position.is_none());
    }

    #[test]
    fn explicit_opt_in_only_and_other_windows_respect_deletion() {
        let dir = std::env::temp_dir().join(format!("codex-last-{}", glib::uuid_string_random()));
        let path = dir.join("visit.json");
        let v = sample();
        assert!(read(&path).unwrap().is_none());
        update(&path, Change::Enable).unwrap();
        assert!(read(&path).unwrap().unwrap()["last"].is_null());
        update(&path, Change::Remember(&v)).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        update(&path, Change::Archived("other")).unwrap();
        assert_eq!(read(&path).unwrap().unwrap()["last"], v.encode().unwrap());
        update(&path, Change::Archived("demo_thread-1")).unwrap();
        assert!(read(&path).unwrap().unwrap()["last"].is_null());
        // Simulate a helper inheriting the directory while another window
        // has it locked. The helper must never extend the critical section.
        let held = crate::file_lock::FileLock::acquire(File::open(&dir).unwrap()).unwrap();
        let inherited = held.duplicate();
        assert!(update(&path, Change::Disable).is_err());
        drop(held);
        update(&path, Change::Disable).unwrap();
        drop(inherited);
        update(&path, Change::Remember(&v)).unwrap();
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }
}
