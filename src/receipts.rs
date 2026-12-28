// Server receipts are revisioned. Only acknowledge the exact revision the
// reader opened, or a turn rendered locally. Never retry a conflict blindly.
use crate::{
    Client, Request,
    alerts::{Alert, Router},
    inbox,
    transcript::string,
};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    rc::Rc,
};

#[derive(Default)]
pub struct Receipts {
    shared: Rc<RefCell<Shared>>,
    pub(crate) alerts: Router,
    // These describe the contents of one transcript, never another task's.
    opened: Option<(String, Value)>,
    rendered: Option<(String, HashSet<String>)>,
}

struct Shared {
    states: HashMap<String, Value>,
    dir: PathBuf,
    // Hashed filenames only. A single directory scan includes negative hits
    // and avoids opening every row's marker each time the list is rebuilt.
    markers: Option<HashSet<String>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            states: HashMap::new(),
            dir: std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| glib::home_dir().join(".local/state"))
                .join("codex-native/unread"),
            markers: None,
        }
    }
}

fn key(web: bool, id: &str) -> String {
    let source = if web { "web" } else { "native" };
    glib::compute_checksum_for_data(
        glib::ChecksumType::Sha256,
        format!("{source}-{id}").as_bytes(),
    )
    .expect("GLib supports SHA256")
    .into()
}

impl Shared {
    fn markers(&mut self) -> &mut HashSet<String> {
        self.markers.get_or_insert_with(|| {
            fs::read_dir(&self.dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()))
                .collect()
        })
    }

    fn mark(&mut self, web: bool, id: &str, unread: bool) {
        let name = key(web, id);
        if unread && self.markers().insert(name.clone()) {
            if !web && self.states.contains_key(id) {
                return;
            }
            if fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.dir)
                .is_ok()
            {
                let _ = fs::File::create_new(self.dir.join(name));
            }
        } else if !unread && self.markers().remove(&name) {
            let _ = fs::remove_file(self.dir.join(name));
        }
    }
}

impl Receipts {
    pub fn fork(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            alerts: self.alerts.clone(),
            opened: None,
            rendered: None,
        }
    }
    pub fn reset_account(&mut self) {
        self.alerts.reset();
        *self.shared.borrow_mut() = Shared::default();
        self.reset_view();
    }
    fn mark(&self, web: bool, id: &str, unread: bool) {
        self.shared.borrow_mut().mark(web, id, unread);
    }
    pub fn unread(&self, web: bool, id: &str) -> bool {
        let mut shared = self.shared.borrow_mut();
        (!web
            && shared
                .states
                .get(id)
                .is_some_and(|s| !s["firstUnread"].is_null()))
            || shared.markers().contains(&key(web, id))
    }
    pub fn reset_view(&mut self) {
        self.opened = None;
        self.rendered = None;
    }
    pub fn opening(&mut self, id: &str) {
        self.reset_view();
        self.opened = Some((
            id.into(),
            self.shared
                .borrow()
                .states
                .get(id)
                .cloned()
                .unwrap_or_default(),
        ));
    }

    fn visible(&self, foreground: bool, web: bool, id: &str) -> bool {
        foreground
            && (web
                || self.opened.as_ref().is_some_and(|(thread, _)| thread == id)
                || self
                    .rendered
                    .as_ref()
                    .is_some_and(|(thread, _)| thread == id))
    }
    // A chain of queued turns can finish out of view. The server points to
    // the first unread turn, which may be earlier than the last one received.
    fn displayed(&mut self, thread: &str, turn: &str) {
        if self.rendered.as_ref().is_some_and(|(id, _)| id != thread) {
            self.rendered = None;
        }
        let (_, turns) = self
            .rendered
            .get_or_insert_with(|| (thread.into(), HashSet::new()));
        if !turn.is_empty() {
            turns.insert(turn.into());
        }
    }
    fn revision(&self, id: &str) -> Option<String> {
        let shared = self.shared.borrow();
        let state = shared.states.get(id)?;
        let pos = &state["firstUnread"];
        if pos.is_null() {
            return None;
        }
        let opened = self
            .opened
            .as_ref()
            .is_some_and(|(thread, s)| thread == id && s == state);
        let rendered = self.rendered.as_ref().is_some_and(|(thread, turns)| {
            thread == id
                && pos["turnId"]
                    .as_str()
                    .is_some_and(|turn| turns.contains(turn))
        });
        (opened || rendered)
            .then(|| state["revision"].as_str().map(str::to_owned))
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
        if id.is_empty() || string(&state["revision"]).is_empty() {
            return;
        }
        let mut shared = self.shared.borrow_mut();
        shared.states.insert(id.into(), state.clone());
        // When another client reads a turn, its receipt supersedes our marker.
        if state["firstUnread"].is_null() {
            shared.mark(false, id, false);
        }
    }
}
impl Client {
    pub fn paint_receipt(&mut self, index: usize, web: bool, id: &str) {
        if let Some(row) = self.ui.list.row_at_index(index as i32) {
            if self.active.receipts.unread(web, id) {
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
        if (!web && !self.ready)
            || !self.ui.window.is_active()
            || !self.ui.panel.is_mapped()
            || !self.ui.follow.following()
            || self.active.phase == crate::Phase::Loading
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
        let Some(id) = (if web { &self.web.id } else { &self.active.id }).clone() else {
            return;
        };
        if !self.active.receipts.visible(self.foreground, web, &id) {
            return;
        }
        self.active.receipts.mark(web, &id, false);
        if !web
            && let Some(rev) = self.active.receipts.revision(&id)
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
                .active
                .receipts
                .shared
                .borrow()
                .states
                .get(id)
                .is_some_and(|s| s["revision"] == revision)
        {
            return;
        }
        if result["readState"].is_object() {
            self.active.receipts.update(id, &result["readState"]);
        } else if self.active.id.as_deref() == Some(id) {
            // A newer completion may have arrived while this request was in flight.
            self.active.receipts.reset_view();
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
        } else if local && let Some(alert) = self.active.goal.outcome {
            alert
        } else {
            Alert::Done
        };
        alert.send_for(self, false, id);
        if local {
            self.active.receipts.displayed(id, string(&turn["id"]));
        }
        self.active.receipts.mark(false, id, true);
        if local {
            self.viewed();
        }
        self.repaint_receipt(false, id);
    }
    pub fn web_completed(&mut self) {
        if let Some(id) = &self.web.id {
            self.active.receipts.mark(true, id, true);
            Alert::Done.send_for(self, true, id);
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
        assert_eq!(r.revision("x").as_deref(), None);
        r.opening("x");
        assert_eq!(r.revision("x").as_deref(), Some("1"));
        r.update("x", &json!({"revision":"2","firstUnread":{"turnId":"new"}}));
        assert_eq!(r.revision("x").as_deref(), None);
        r.displayed("x", "new");
        r.displayed("x", "newer");
        assert_eq!(r.revision("x").as_deref(), Some("2"));
        r.reset_view();
        assert_eq!(r.revision("x").as_deref(), None);
    }
}

#[cfg(test)]
mod shared_tests {
    use super::*;
    #[test]
    fn tasks_share_updates_but_not_which_turn_the_reader_saw() {
        let mut front = Receipts::default();
        let mut other = front.fork();
        other.update("x", &json!({"revision":"a","firstUnread":{"turnId":"t"}}));
        assert!(front.unread(false, "x"));
        assert!(!front.visible(true, false, "x"));
        other.displayed("x", "t");
        assert!(!other.visible(false, false, "x"));
        assert!(!other.visible(false, true, "x"));
        assert!(other.visible(true, false, "x"));
        assert!(other.visible(true, true, "web"));
        assert_eq!(other.revision("x").as_deref(), Some("a"));
        assert_eq!(front.revision("x"), None);
        front.opening("x");
        assert_eq!(front.revision("x").as_deref(), Some("a"));
        other.update("x", &json!({"revision":"b","firstUnread":{"turnId":"u"}}));
        assert_eq!(front.revision("x"), None);
        assert_eq!(other.revision("x"), None);
        assert_eq!(front.fork().revision("x"), None);
        other.reset_account();
        assert_eq!(front.revision("x"), None);
    }

    #[test]
    fn fallback_markers_are_shared_cached_and_source_specific() {
        let tmp =
            std::env::temp_dir().join(format!("codex-receipts-{}", glib::uuid_string_random()));
        fs::create_dir(&tmp).unwrap();
        let front = Receipts::default();
        front.shared.borrow_mut().dir = tmp.clone();
        let other = front.fork();
        assert!(!front.unread(true, "a"));
        other.mark(true, "a", true);
        assert!(front.unread(true, "a"));
        assert!(!front.unread(false, "a"));
        assert!(tmp.join(key(true, "a")).is_file());
        let reload = Receipts::default();
        reload.shared.borrow_mut().dir = tmp.clone();
        assert!(reload.unread(true, "a"));
        front.mark(true, "a", false);
        assert!(!other.unread(true, "a"));
        assert!(!tmp.join(key(true, "a")).exists());
        assert!(reload.unread(true, "a")); // Independent cache, no disk access per paint.
        fs::remove_dir(tmp).unwrap();
    }
}
