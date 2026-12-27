// Server receipts are revisioned. Only acknowledge the exact revision the
// reader opened, or a turn rendered locally. Never retry a conflict blindly.
use crate::{Client, Request, alerts::Alert, inbox, transcript::string};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

#[derive(Default)]
pub struct Receipts {
    states: HashMap<String, Value>,
    // Fallback for older servers and browser chats. No titles or message text.
    local: HashSet<String>,
    opened: Option<(String, Value)>,
    rendered: Option<(String, String)>,
}
fn key(web: bool, id: &str) -> String {
    format!("{}-{id}", if web { "web" } else { "native" })
}
fn file(key: &str) -> PathBuf {
    let name = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, key.as_bytes());
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join("codex-native/unread")
        .join(name.expect("GLib supports SHA256").as_str())
}
impl Receipts {
    fn mark(&mut self, web: bool, id: &str, unread: bool) {
        let key = key(web, id);
        if unread && self.local.insert(key.clone()) {
            if !web && self.states.contains_key(id) {
                return;
            }
            let path = file(&key);
            if fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path.parent().unwrap())
                .is_ok()
            {
                let _ = fs::File::create_new(path);
            }
        } else if !unread && self.local.remove(&key) {
            let _ = fs::remove_file(file(&key));
        }
    }
    pub fn unread(&mut self, web: bool, id: &str) -> bool {
        let key = key(web, id);
        if !web && let Some(s) = self.states.get(id) {
            return !s["firstUnread"].is_null() || self.local.contains(&key);
        }
        if self.local.contains(&key) {
            return true;
        }
        if file(&key).is_file() {
            self.local.insert(key);
            return true;
        }
        false
    }
    pub fn reset_view(&mut self) {
        self.opened = None;
        self.rendered = None;
    }
    pub fn opening(&mut self, id: &str) {
        self.opened = Some((id.into(), self.states.get(id).cloned().unwrap_or_default()));
    }
    fn revision(&self, id: &str) -> Option<&str> {
        let state = self.states.get(id)?;
        let pos = &state["firstUnread"];
        if pos.is_null() {
            return None;
        }
        let opened = self
            .opened
            .as_ref()
            .is_some_and(|(thread, s)| thread == id && s == state);
        let rendered = self.rendered.as_ref().is_some_and(|(thread, turn)| {
            thread == id && !turn.is_empty() && pos["turnId"] == *turn
        });
        (opened || rendered)
            .then(|| state["revision"].as_str())
            .flatten()
    }
    pub fn page(&mut self, r: &Value) {
        if let Some(map) = r["readStates"].as_object() {
            for (id, state) in map {
                self.update(id, state);
            }
        }
    }
    pub fn update(&mut self, id: &str, state: &Value) {
        if id.is_empty() || !state["revision"].is_string() {
            return;
        }
        self.states.insert(id.into(), state.clone());
        // When another client reads a turn, its receipt supersedes our marker.
        if state["firstUnread"].is_null() {
            self.mark(false, id, false);
        }
    }
}
impl Client {
    pub fn paint_receipt(&mut self, index: usize, web: bool, id: &str) {
        if let Some(row) = self.ui.list.row_at_index(index as i32) {
            if self.receipts.unread(web, id) {
                row.add_css_class("unread");
            } else {
                row.remove_css_class("unread");
            }
        }
    }
    pub fn repaint_receipt(&mut self, web: bool, id: &str) {
        if let Some(i) = self
            .chats
            .iter()
            .position(|row| inbox::web(row) == web && row["id"] == id)
        {
            self.paint_receipt(i, web, id);
        }
    }
    pub fn viewed(&mut self) {
        let web = self.web.active;
        if !self.ui.window.is_active()
            || !self.ui.panel.is_mapped()
            || !self.ui.follow.following()
            || self.phase == crate::Phase::Loading
            || (web
                && !self.web.loaded
                && self
                    .web
                    .id
                    .as_ref()
                    .is_none_or(|id| self.inbox.messages(id).is_empty()))
        {
            return;
        }
        let Some(id) = (if web { &self.web.id } else { &self.id }).clone() else {
            return;
        };
        if !web && self.receipts.rendered.is_none() && self.receipts.opened.is_none() {
            return;
        }
        self.receipts.mark(web, &id, false);
        if !web
            && let Some(rev) = self.receipts.revision(&id).map(str::to_owned)
            && !self
                .pending
                .values()
                .any(|r| matches!(r,Request::Read(_,s,v) if s==&id && *v==rev))
        {
            self.request(
                Request::Read(self.login, id.clone(), rev.clone()),
                "thread/readState/update",
                json!({"threadId":id,"operation":{"type":"read"},"expectedRevision":rev}),
            );
        }
        self.repaint_receipt(web, &id);
    }
    pub fn read_reply(&mut self, login: u64, id: &str, revision: &str, result: &Value) {
        if login != self.login
            || !self
                .receipts
                .states
                .get(id)
                .is_some_and(|s| s["revision"] == revision)
        {
            return;
        }
        if result["readState"].is_object() {
            self.receipts.update(id, &result["readState"]);
        } else {
            // A newer completion may have arrived while this request was in flight.
            self.receipts.reset_view();
        }
        self.repaint_receipt(false, id);
    }
    pub fn completed(&mut self, p: &Value, local: bool) {
        let turn = &p["turn"];
        let id = string(&p["threadId"]);
        if id.is_empty() || turn["status"] == "interrupted" {
            return;
        }
        let alert = if turn["status"] == "failed" || !turn["error"].is_null() {
            Alert::Failed
        } else {
            Alert::Done
        };
        alert.send(&self.ui.window);
        if local {
            self.receipts.rendered = Some((id.into(), string(&turn["id"]).into()));
        }
        self.receipts.mark(false, id, true);
        if local {
            self.viewed();
        }
        self.repaint_receipt(false, id);
    }
    pub fn web_completed(&mut self) {
        if let Some(id) = &self.web.id {
            self.receipts.mark(true, id, true);
            Alert::Done.send(&self.ui.window);
            self.viewed();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advancing_a_revision_does_not_acknowledge_unseen_work() {
        let mut r = Receipts::default();
        r.page(&json!({"readStates":{"x":{"revision":"1","firstUnread":{"type":"threadStart"}}}}));
        assert_eq!(r.revision("x"), None);
        r.opening("x");
        assert_eq!(r.revision("x"), Some("1"));
        r.update("x", &json!({"revision":"2","firstUnread":{"turnId":"new"}}));
        assert_eq!(r.revision("x"), None);
        r.rendered = Some(("x".into(), "new".into()));
        assert_eq!(r.revision("x"), Some("2"));
        r.reset_view();
        assert_eq!(r.revision("x"), None);
    }
}
