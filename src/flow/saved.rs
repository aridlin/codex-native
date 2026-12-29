//! Explicit, reusable copies of paused text queues. Reading a copy can never
//! arm a queue, attach files, grant browser access or submit a turn.
use super::{Draft, Queue, State};
use crate::file_lock::{FileLock, read_private};
use gtk::glib;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const MAX: usize = 2 * 1024 * 1024;
const INVALID: &str = "Could not read the saved copy. Left it unchanged.";
const PRIVATE: &str = "Cannot access the private queue folder. Reopen the queue to retry.";
const STALE: &str = "The saved copy changed in another window. Reopen the queue.";
const LARGE: &str = "Save up to 64 messages, 256 KiB each and 2 MiB in total.";
type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Saved {
    path: PathBuf,
    pub texts: Vec<String>,
}

fn location(account: &Value, thread: &str) -> Option<PathBuf> {
    if !crate::inbox::valid_id(thread) {
        return None;
    }
    let account = crate::remote::account_key(account)?;
    let id = glib::compute_checksum_for_data(
        glib::ChecksumType::Sha256,
        format!("{account}/{thread}").as_bytes(),
    )?;
    Some(
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("codex-native/queues")
            .join(format!("{id}.json")),
    )
}

fn validate(texts: &[String]) -> Result<()> {
    if texts.is_empty()
        || texts.len() > 64
        || texts.iter().any(|t| t.len() > 256 * 1024)
        || texts.iter().map(String::len).sum::<usize>() > MAX
    {
        return Err(LARGE);
    }
    if texts
        .iter()
        .any(|t| t.trim().is_empty() || t.contains('\0') || crate::commands::parse(t).is_some())
    {
        return Err("Only ordinary text messages can be saved.");
    }
    Ok(())
}

pub(super) fn capture(queue: &Queue) -> Result<Vec<String>> {
    if queue.jobs.len() > 64 || queue.jobs.iter().map(|j| j.text.len()).sum::<usize>() > MAX {
        return Err(LARGE);
    }
    let plain = crate::server::steer("", "", "")["input"].take();
    if queue.jobs.iter().any(|j| {
        !j.labels.is_empty() || !j.paths.is_empty() || !j.references.is_empty() || j.files != plain
    }) {
        return Err(
            "Only text queues can be saved. Files, skills and mentions stay in this window.",
        );
    }
    let texts = queue
        .jobs
        .iter()
        .map(|d| d.text.clone())
        .collect::<Vec<_>>();
    validate(&texts)?;
    Ok(texts)
}

fn read(path: &Path) -> Result<Vec<String>> {
    let parent = path.parent().ok_or(PRIVATE)?;
    match parent.symlink_metadata() {
        Ok(meta) if meta.is_dir() && std::os::unix::fs::MetadataExt::mode(&meta) & 0o077 == 0 => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        _ => return Err(PRIVATE),
    }
    let Some(bytes) = read_private(path, (MAX * 6 + 4096) as u64).map_err(|_| PRIVATE)? else {
        return Ok(vec![]);
    };
    let mut v = serde_json::from_slice::<Value>(&bytes).map_err(|_| INVALID)?;
    if v["version"] != 1 || v["messages"].as_array().is_none_or(|a| a.len() > 64) {
        return Err(INVALID);
    }
    let texts: Vec<String> = serde_json::from_value(v["messages"].take()).map_err(|_| INVALID)?;
    validate(&texts).map_err(|_| INVALID)?;
    Ok(texts)
}

impl Saved {
    pub fn open(identity: &Value, thread: &str) -> Result<Option<Self>> {
        let Some(path) = location(identity, thread) else {
            return Ok(None);
        };
        let texts = read(&path)?;
        Ok(Some(Self { path, texts }))
    }
    pub fn current(&self) -> Result<()> {
        if read(&self.path)? != self.texts {
            Err(STALE)
        } else {
            Ok(())
        }
    }
    pub fn replace(&mut self, texts: Vec<String>) -> Result<()> {
        let _lock = FileLock::private_parent(&self.path).map_err(|_| PRIVATE)?;
        self.current()?;
        if texts.is_empty() {
            fs::remove_file(&self.path).map_err(|_| PRIVATE)?;
        } else {
            validate(&texts)?;
            let raw = json!({"version":1,"messages":texts}).to_string();
            glib::file_set_contents_full(
                &self.path,
                raw.as_bytes(),
                glib::FileSetContentsFlags::CONSISTENT,
                0o600,
            )
            .map_err(|_| PRIVATE)?;
        }
        self.texts = texts;
        Ok(())
    }
}

impl State {
    pub(super) fn restore_copy(
        &mut self,
        thread: &str,
        texts: &[String],
        serial: &mut u64,
        other: usize,
    ) -> Result<()> {
        validate(texts)?;
        if self.queued(thread) || self.sending() || self.editing.is_some() || self.launch.is_some()
        {
            return Err("Finish the current queue before loading a saved copy.");
        }
        let bytes = texts.iter().map(String::len).sum::<usize>();
        if !self.room(other.saturating_add(bytes), None) {
            return Err(super::FULL);
        }
        let jobs = texts
            .iter()
            .map(|text| {
                *serial += 1;
                Draft::plain(*serial, text.clone(), false)
            })
            .collect();
        self.queues.insert(
            thread.to_owned(),
            Queue {
                jobs,
                index: 0,
                revision: 0,
            },
        );
        self.pause();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};
    #[test]
    fn separate_by_verified_user_workspace_and_thread() {
        let a = json!({"account":{"type":"chatgpt"},"userId":"Ada","workspaceRouting":{"chatgptAccountId":"abc"}});
        let mut b = a.clone();
        let k = location(&a, "t1").unwrap();
        assert_ne!(k, location(&a, "t2").unwrap());
        b["userId"] = json!("Ben");
        assert_ne!(k, location(&b, "t1").unwrap());
        b["workspaceRouting"]["chatgptAccountId"] = Value::Null;
        assert!(location(&b, "t1").is_none());
        assert!(location(&a, "../t1").is_none());
    }
    #[test]
    fn save_reload_erase_and_reject_stale_or_linked_copies() {
        let dir = std::env::temp_dir().join(format!("queue-{}", glib::uuid_string_random()));
        let path = dir.join("test.json");
        let mut first = Saved {
            path: path.clone(),
            texts: vec![],
        };
        let texts = vec!["Check fonts".into(), "Żółć\n🌲".into()];
        first.replace(texts.clone()).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let mut second = Saved {
            path: path.clone(),
            texts: read(&path).unwrap(),
        };
        assert_eq!(second.texts, texts);
        second.replace(vec!["Updated".into()]).unwrap();
        assert_eq!(first.replace(vec![]), Err(STALE));
        assert_eq!(first.current(), Err(STALE));
        second.replace(vec![]).unwrap();
        assert!(!path.exists());
        symlink("missing", &path).unwrap();
        assert_eq!(read(&path), Err(PRIVATE));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn never_restores_permissions_or_merges_or_rearms() {
        let mut state = State::default();
        let mut serial = 20;
        let s = vec!["Read".into(), "Report".into()];
        state.restore_copy("work", &s, &mut serial, 0).unwrap();
        assert!(!state.armed("work"));
        let q = state.queues.get_mut("work").unwrap();
        assert_eq!(q.index, 0);
        assert_eq!(capture(q), Ok(s.clone()));
        assert!(!q.jobs[0].browser);
        assert_eq!(q.jobs[1].id, 22);
        q.jobs[0].files[0]["text"] = json!("file contents");
        assert!(capture(q).is_err());
        assert!(state.restore_copy("work", &s, &mut serial, 0).is_err());
        assert!(
            state
                .restore_copy("next", &s, &mut serial, 128 * 1024 * 1024)
                .is_err()
        );
        assert_eq!(serial, 22);
        for bad in [
            vec![],
            vec![" ".into()],
            vec!["/plan".into()],
            vec!["x".into(); 65],
            vec!["x".repeat(256 * 1024 + 1)],
        ] {
            assert!(validate(&bad).is_err());
        }
    }
}
