//! Only the native thread UUIDs needed by includedThreadIds are reversible.
//! Browser/imported conversations are matched against a local digest.
use crate::{
    Client, Request, inbox,
    transcript::{items, string},
};
use gtk::glib;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

fn hash(text: &str) -> String {
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, text.as_bytes())
        .expect("GLib supports SHA256")
        .to_string()
}

fn path(root: &Path, account: &Value) -> Option<PathBuf> {
    let user = account["userId"].as_str()?;
    let workspace = account["workspaceRouting"]["chatgptAccountId"].as_str()?;
    if account["account"]["type"] != "chatgpt"
        || [user, workspace].iter().any(|id| {
            id.is_empty()
                || id.len() > 256
                || id.chars().any(|c| c.is_control() || c.is_whitespace())
        })
    {
        return None;
    }
    let key = hash(&json!([user, workspace]).to_string());
    Some(root.join(format!("{key}.json")))
}

#[derive(Default)]
pub struct Pins {
    file: Option<PathBuf>,
    native: BTreeSet<String>,
    web: BTreeSet<String>,
    // Only keep the row metadata in memory, scoped to this login.
    pub rows: BTreeMap<String, Value>,
    batch: u64,
    pending: BTreeMap<u64, Vec<String>>,
}

impl Pins {
    fn load(file: Option<PathBuf>) -> Self {
        let mut pins = Self {
            file,
            ..Default::default()
        };
        let Some(path) = &pins.file else {
            return pins;
        };
        let Ok(raw) = fs::read(path) else {
            return pins;
        };
        let Ok(data) = serde_json::from_slice::<Value>(&raw) else {
            return pins;
        };
        pins.native = items(&data["codex"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| inbox::valid_id(s))
            .map(str::to_owned)
            .collect();
        pins.web = items(&data["chatgpt"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_owned)
            .collect();
        pins
    }

    fn save(&self) -> Result<(), ()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(file.parent().ok_or(())?)
            .map_err(|_| ())?;
        let body = json!({"codex":self.native,"chatgpt":self.web}).to_string();
        glib::file_set_contents_full(
            file,
            body.as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|_| ())
    }

    pub fn contains(&self, web: bool, id: &str) -> bool {
        if web {
            !self.web.is_empty() && self.web.contains(&hash(id))
        } else {
            self.native.contains(id)
        }
    }

    pub fn set(&mut self, web: bool, id: &str, pin: bool) -> Result<bool, ()> {
        if !inbox::valid_id(id) {
            return Err(());
        }
        let key = if web { hash(id) } else { id.to_owned() };
        let entries = if web { &mut self.web } else { &mut self.native };
        let changed = if pin {
            entries.insert(key.clone())
        } else {
            entries.remove(&key)
        };
        if changed && self.save().is_err() {
            let entries = if web { &mut self.web } else { &mut self.native };
            if pin {
                entries.remove(&key);
            } else {
                entries.insert(key);
            }
            return Err(());
        }
        if !web && !pin {
            self.discard_row(id);
        }
        Ok(self.file.is_some())
    }

    // Archive and unpin may race a background page. Never reinsert the
    // removed row when an older includedThreadIds response arrives.
    pub fn discard_row(&mut self, id: &str) {
        self.rows.remove(id);
        for ids in self.pending.values_mut() {
            ids.retain(|entry| entry != id);
        }
    }

    // A pin can be older than every loaded ordinary page. Ask for missing
    // IDs independently, preserving the sidebar's query and pagination cursor.
    fn batches(&mut self, page: &[Value]) -> Vec<(u64, Value)> {
        self.pending.clear();
        let mut missing = self.native.clone();
        for row in page {
            let id = string(&row["id"]);
            if !inbox::web(row) && missing.remove(id) {
                self.rows.insert(id.to_owned(), row.clone());
            }
        }
        let ids: Vec<_> = missing.into_iter().collect();
        let mut calls = Vec::new();
        for chunk in ids.chunks(100) {
            self.batch += 1;
            self.pending.insert(self.batch, chunk.to_vec());
            calls.push((
                self.batch,
                json!({"currentAccountOnly":true,"archived":false,
                "modelProviders":[],"includedThreadIds":chunk,"limit":chunk.len()}),
            ));
        }
        calls
    }

    fn accept(&mut self, batch: u64, reply: &Value) -> Option<Vec<String>> {
        let requested = self.pending.remove(&batch)?;
        if !reply["error"].is_null() {
            return None;
        }
        let data = reply["result"]["data"].as_array()?;
        for id in &requested {
            self.rows.remove(id);
        }
        let mut accepted = Vec::new();
        for row in data {
            let id = string(&row["id"]);
            if inbox::web(row)
                || row["archived"] == true
                || !self.native.contains(id)
                || !requested.iter().any(|k| k == id)
            {
                continue;
            }
            self.rows.insert(id.to_owned(), row.clone());
            accepted.push(id.to_owned());
        }
        Some(accepted)
    }
}

impl Client {
    pub fn pin_account(&mut self, account: &Value) {
        let root = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("codex-native/pins");
        self.inbox.pins = Pins::load(path(&root, account));
        self.render_list();
        if !self
            .pending
            .values()
            .any(|r| matches!(r,Request::List(seq,false) if *seq==self.latest))
        {
            self.refresh_pins();
        }
    }

    pub fn refresh_pins(&mut self) {
        if self.inbox.archived || !self.ready {
            return;
        }
        for (batch, params) in self.inbox.pins.batches(&self.inbox.codex) {
            self.request(Request::Pins(self.login, batch), "thread/list", params);
        }
    }

    pub fn pin_reply(&mut self, login: u64, batch: u64, reply: &Value) {
        if login != self.login || self.inbox.archived || !self.ready {
            return;
        }
        if let Some(ids) = self.inbox.pins.accept(batch, reply) {
            for id in ids {
                self.active
                    .receipts
                    .update(&id, &reply["result"]["readStates"][&id]);
            }
            self.render_list();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn identity(user: &str, workspace: &str) -> Value {
        json!({"account":{"type":"chatgpt"},"userId":user,"workspaceRouting":{"chatgptAccountId":workspace}})
    }

    #[test]
    fn private_state_scopes_accounts_and_products() {
        let root = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let local = path(&root, &identity("example-user", "example-team")).unwrap();
        let other = path(&root, &identity("example-user", "other-team")).unwrap();
        assert_ne!(local, other);
        assert_ne!(
            local,
            path(&root, &identity("other-user", "example-team")).unwrap()
        );
        assert!(path(&root, &identity("", "example-team")).is_none());
        assert!(path(&root, &identity("example-user ", "example-team")).is_none());
        assert!(path(&root, &Value::Null).is_none());
        let name = local.file_stem().unwrap().to_str().unwrap();
        assert!(name.len() == 64 && name.bytes().all(|c| c.is_ascii_hexdigit()));
        let mut p = Pins::load(Some(local.clone()));
        assert!(p.set(true, "browser-only", true).unwrap());
        assert!(p.set(false, "native", true).unwrap());
        let stored = fs::read_to_string(&local).unwrap();
        assert!(!stored.contains("browser-only"));
        assert!(!stored.contains("example-user"));
        assert_eq!(
            fs::metadata(&local).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let mut reloaded = Pins::load(Some(local.clone()));
        assert!(reloaded.contains(true, "browser-only"));
        assert!(!reloaded.contains(false, "browser-only"));
        assert!(reloaded.contains(false, "native"));
        assert!(!reloaded.contains(true, "native"));
        assert!(!Pins::load(Some(other)).contains(false, "native"));
        reloaded.set(false, "native", false).unwrap();
        assert!(!Pins::load(Some(local.clone())).contains(false, "native"));
        fs::remove_file(local).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn fetches_only_missing_native_pins_in_account_scoped_batches() {
        let mut p = Pins::default();
        for n in 0..103 {
            assert!(!p.set(false, &format!("native-{n}"), true).unwrap());
        }
        assert!(!p.set(true, "web", true).unwrap());
        let calls = p.batches(&[json!({"id":"native-0"})]);
        assert_eq!(calls.len(), 2);
        let mut seen = BTreeSet::new();
        for (_, query) in &calls {
            assert_eq!(query["currentAccountOnly"], true);
            assert_eq!(query["archived"], false);
            let ids = items(&query["includedThreadIds"]);
            assert!(ids.len() <= 100);
            assert_eq!(query["limit"], ids.len());
            for id in ids {
                assert!(id != "native-0" && id != "web");
                assert!(seen.insert(string(id)));
            }
        }
        assert_eq!(seen.len(), 102);
    }

    #[test]
    fn old_or_unrequested_rows_cannot_replace_visible_pins() {
        let mut pins = Pins::default();
        pins.set(false, "old", true).unwrap();
        pins.set(false, "archived", true).unwrap();
        let previous = pins.batches(&[])[0].0;
        let batch = pins.batches(&[])[0].0;
        pins.discard_row("archived");
        let reply = json!({"result":{"data":[
            {"id":"old","name":"Earlier"}, {"id":"archived"}, {"id":"unknown"},
            {"id":"old","product":"chatgpt","name":"Wrong product"}
        ]}});
        assert!(pins.accept(previous, &reply).is_none());
        assert_eq!(pins.accept(batch, &reply).unwrap(), vec!["old"]);
        assert_eq!(pins.rows["old"]["name"], "Earlier");
        assert_eq!(pins.rows.len(), 1);
        let pending = pins.batches(&[])[0].0;
        pins.set(false, "old", false).unwrap();
        pins.accept(pending, &reply).unwrap();
        assert!(!pins.rows.contains_key("old"));
    }
}
