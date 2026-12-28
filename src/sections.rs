//! Sections belong to the Codex server. A filter is only a window view.
//! Never forward a ChatGPT ID, and never turn a filter into a project path.
mod dialog;
use crate::{Client, Event, Request as Rpc, emit, inbox, transcript::string};
use gtk::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub id: Option<String>,
    pub name: String,
}
impl Filter {
    fn unfiled() -> Self {
        Self {
            id: None,
            name: "Unfiled".into(),
        }
    }
    pub fn apply(&self, params: &mut Value) {
        params["sectionId"] = json!(self.id);
        if self.id.is_some() {
            params["sortKey"] = json!("section_position");
            params["sortDirection"] = json!("asc");
        }
    }
    pub fn includes(&self, row: &Value) -> bool {
        match &self.id {
            None => row["section"].is_null(),
            Some(id) => row["section"]["id"] == *id,
        }
    }
}
#[derive(Clone)]
struct Section {
    id: String,
    name: String,
    appearance: Value,
}
impl Section {
    fn parse(value: &Value) -> Option<Self> {
        let id = string(&value["id"]);
        let name = string(&value["name"]);
        if !inbox::valid_id(id) || name.trim().is_empty() || name.contains('\0') {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            name: name.to_owned(),
            appearance: value["appearance"].clone(),
        })
    }
    fn filter(&self) -> Filter {
        Filter {
            id: Some(self.id.clone()),
            name: self.name.clone(),
        }
    }
    fn builtin(&self) -> bool {
        // Reserved section supplied even in a fresh Codex profile.
        self.id == "01984de2-8f74-7c91-a3b2-5c5e937cf318"
    }
}
fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 96 && !s.chars().any(char::is_control)
}
struct Chat {
    id: String,
    name: String,
    current: Option<String>,
}
#[derive(Clone)]
pub enum Action {
    Open,
    Clear,
    Move(u64, String),
    Close(u64),
    Choose(u64, Option<Filter>),
    Save(u64, Option<String>, String),
    Delete(u64, String),
    First(u64, String),
    Timeout(u64),
}
pub struct Request {
    token: u64,
    login: u64,
    op: Op,
}
enum Op {
    List(Option<String>),
    Create(String),
    Rename(Section, String),
    Delete(String),
    Move {
        thread: String,
        destination: Option<String>,
        before: Option<String>,
    },
}
impl Op {
    fn rpc(&self) -> (&'static str, Value) {
        match self {
            Self::List(cursor) => ("threadSection/list", json!({"limit":100,"cursor":cursor})),
            Self::Create(name) => ("threadSection/create", json!({"name":name})),
            Self::Rename(s, name) => (
                "threadSection/update",
                json!({"sectionId":s.id,"appearance":s.appearance,"name":name}),
            ),
            Self::Delete(id) => ("threadSection/delete", json!({"sectionId":id})),
            Self::Move {
                thread,
                destination,
                before,
            } => (
                "thread/section/move",
                json!({"threadId":thread,"sectionId":destination,"beforeThreadId":before}),
            ),
        }
    }
}

#[derive(Default)]
pub struct State(Option<Session>);
struct Session {
    token: u64,
    login: u64,
    chat: Option<Chat>,
    dialog: dialog::Dialog,
    rows: Vec<Section>,
    cursors: Vec<String>,
    busy: bool,
}
impl State {
    pub fn reset(&mut self) {
        if let Some(s) = self.0.take() {
            s.dialog.window.close()
        }
    }
}
impl Session {
    fn custom(&self, id: &str) -> Option<&Section> {
        self.rows.iter().find(|s| s.id == id && !s.builtin())
    }
    fn update(&mut self, notice: &str) {
        self.busy = false;
        self.dialog.ready(notice);
    }
    fn target(&self, filter: &Filter) -> bool {
        filter
            .id
            .as_ref()
            .is_none_or(|id| self.rows.iter().any(|r| &r.id == id))
    }
}

impl Client {
    fn section_request(&mut self, token: u64, op: Op) {
        let (method, params) = op.rpc();
        if let Some(s) = self.sections.0.as_mut().filter(|s| s.token == token) {
            s.busy = true;
            s.dialog.wait(matches!(op, Op::List(_)));
        }
        self.request(
            Rpc::Sections(Request {
                token,
                login: self.login,
                op,
            }),
            method,
            params,
        );
        let seq = self.serial;
        let tx = self.active.tx.for_page(0);
        gtk::glib::timeout_add_seconds_local_once(25, move || {
            emit(&tx, Event::Sections(Action::Timeout(seq)))
        });
    }
    fn set_section(&mut self, filter: Option<Filter>) {
        self.sections.reset();
        self.inbox.scope = filter;
        self.inbox.archived = false;
        self.ui.archive.set_active(false);
        self.ui
            .search
            .set_placeholder_text(Some(if self.inbox.scope.is_some() {
                "Search section"
            } else {
                "Search chats"
            }));
        self.ui.search.set_text("");
        self.inbox.reset_page(String::new());
        self.inbox.codex.clear();
        self.cursor = Value::Null;
        self.ui.show_sidebar();
        self.render_list();
        self.list(false);
    }
    fn open_sections(&mut self, chat: Option<Chat>) {
        self.sections.reset();
        let token = self.serial + 1;
        let dialog = dialog::Dialog::new(self, token, chat.as_ref());
        self.sections.0 = Some(Session {
            token,
            login: self.login,
            dialog,
            chat,
            rows: vec![],
            cursors: vec![],
            busy: false,
        });
        self.section_request(token, Op::List(None));
    }
    pub fn section_action(&mut self, a: Action) {
        if let Action::Timeout(seq) = a {
            if let Some(Rpc::Sections(req)) = self.pending.remove(&seq)
                && req.login == self.login
            {
                if self
                    .sections
                    .0
                    .as_ref()
                    .is_some_and(|s| s.token == req.token)
                {
                    self.sections.reset();
                }
                self.ui.message(
                    "No response. Reopen Sections to check before retrying.",
                    true,
                );
                self.list(false);
            }
            return;
        }
        if let Action::Close(token) = a {
            if self.sections.0.as_ref().is_some_and(|s| s.token == token) {
                self.sections.0 = None;
            }
            return;
        }
        if !self.ready {
            self.ui
                .message("Reconnect to Codex to manage sections.", true);
            return;
        }
        match a {
            Action::Open => return self.open_sections(None),
            Action::Clear => return self.set_section(None),
            Action::Move(login, ref id) | Action::First(login, ref id) => {
                if self.login != login || self.inbox.archived || !inbox::valid_id(id) {
                    return;
                }
                let Some(row) = self.chats.iter().find(|r| !inbox::web(r) && r["id"] == *id) else {
                    return;
                };
                if matches!(a, Action::First(..)) {
                    let Some(section) = self.inbox.scope.as_ref().and_then(|f| f.id.clone()) else {
                        return;
                    };
                    let Some(first) = self.chats.first() else {
                        return;
                    };
                    let before = string(&first["id"]);
                    if self.inbox.query.is_empty()
                        && before != id
                        && first["section"]["id"] == section
                        && row["section"]["id"] == section
                    {
                        self.section_request(
                            0,
                            Op::Move {
                                thread: id.clone(),
                                destination: Some(section),
                                before: Some(before.into()),
                            },
                        );
                    }
                    return;
                }
                return self.open_sections(Some(Chat {
                    id: id.clone(),
                    name: inbox::full_name(row),
                    current: row["section"]["id"].as_str().map(str::to_owned),
                }));
            }
            _ => {}
        }
        let Some(s) = self.sections.0.as_ref() else {
            return;
        };
        if s.login != self.login || s.busy || !s.dialog.window.is_visible() {
            return;
        }
        let token = s.token;
        let op = match a {
            Action::Choose(key, filter) if key == token => {
                if filter.as_ref().is_some_and(|f| !s.target(f)) {
                    return;
                }
                if let Some(chat) = &s.chat {
                    let Some(f) = filter else { return };
                    if chat.current == f.id {
                        return;
                    }
                    Op::Move {
                        thread: chat.id.clone(),
                        destination: f.id,
                        before: None,
                    }
                } else {
                    return self.set_section(filter);
                }
            }
            Action::Save(key, id, text) if key == token => {
                let name = text.trim().to_owned();
                if !valid_name(&name) {
                    s.dialog
                        .message("Enter a section name of up to 96 characters.");
                    return;
                }
                if let Some(id) = id {
                    let Some(old) = s.custom(&id) else { return };
                    Op::Rename(old.clone(), name)
                } else {
                    Op::Create(name)
                }
            }
            Action::Delete(key, id) if key == token && s.custom(&id).is_some() => Op::Delete(id),
            _ => return,
        };
        self.section_request(token, op);
    }
    pub fn section_reply(&mut self, request: Request, v: &Value) {
        let Request { token, login, op } = request;
        if !self.ready || login != self.login {
            return;
        }
        let r = &v["result"];
        let session = self.sections.0.as_mut().filter(|s| s.token == token);
        let ok = v["error"].is_null() && r.is_object();
        let error = match &op {
            Op::List(_) => "Sections unavailable. Check your Codex version and retry.",
            Op::Create(_) => "Could not create the section. Check the name.",
            Op::Rename(..) => "Could not rename this section. Refresh and retry.",
            Op::Delete(_) => "Could not delete the section. Refresh and retry.",
            Op::Move { .. } => "Could not move this chat. Refresh and retry.",
        };
        if !ok {
            if let Some(s) = session {
                s.update(error)
            } else if !matches!(op, Op::List(_)) {
                self.ui.message(error, true)
            }
            return;
        }
        match op {
            Op::List(_) => {
                let Some(s) = session else { return };
                let Some(data) = r["data"].as_array() else {
                    s.update(error);
                    return;
                };
                for item in data {
                    if let Some(section) = Section::parse(item)
                        && !s.rows.iter().any(|r| r.id == section.id)
                    {
                        s.rows.push(section)
                    }
                }
                if let Some(cursor) = r["nextCursor"].as_str().filter(|s| !s.is_empty()) {
                    if s.cursors.len() >= 9 || s.cursors.iter().any(|c| c == cursor) {
                        s.update("Incomplete section list. Reopen to retry.");
                        return;
                    }
                    s.cursors.push(cursor.into());
                    self.section_request(token, Op::List(Some(cursor.into())));
                    return;
                }
                s.dialog
                    .render(&s.rows, s.chat.as_ref(), self.inbox.scope.as_ref());
                s.update("");
                return;
            }
            Op::Create(_) | Op::Rename(..) => {
                let Some(saved) = Section::parse(&r["section"]) else {
                    if let Some(s) = session {
                        s.update(error)
                    }
                    return;
                };
                if let Op::Rename(old, _) = &op
                    && old.id != saved.id
                {
                    if let Some(s) = session {
                        s.update(error)
                    }
                    return;
                }
                if let Some(current) = self.inbox.scope.as_mut()
                    && current.id.as_ref() == Some(&saved.id)
                {
                    current.name = saved.name.clone();
                }
                if let Some(s) = session {
                    s.rows.retain(|row| row.id != saved.id);
                    s.rows.insert(0, saved);
                    s.dialog
                        .render(&s.rows, s.chat.as_ref(), self.inbox.scope.as_ref());
                    s.update(if matches!(op, Op::Create(_)) {
                        "Section created. Select it from the list."
                    } else {
                        "Section renamed."
                    });
                }
            }
            Op::Delete(id) => {
                if let Some(s) = session {
                    s.rows.retain(|row| row.id != id);
                    s.dialog
                        .render(&s.rows, s.chat.as_ref(), self.inbox.scope.as_ref());
                    s.update("Section deleted. Its chats are now unfiled.");
                }
                if self.inbox.scope.as_ref().and_then(|f| f.id.as_ref()) == Some(&id) {
                    self.set_section(None);
                    return;
                }
            }
            Op::Move { destination, .. } => {
                if session.is_some() {
                    self.sections.reset()
                }
                self.ui.message(
                    if destination.is_some() {
                        "Chat moved in Codex"
                    } else {
                        "Chat removed from section"
                    },
                    false,
                );
            }
        }
        self.list(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_and_unfiled_filters_are_distinct_from_all() {
        let mut p = json!({"sortKey":"updated_at","currentAccountOnly":true});
        assert!(p.get("sectionId").is_none());
        Filter::unfiled().apply(&mut p);
        assert_eq!(p.get("sectionId"), Some(&Value::Null));
        assert_eq!(p["sortKey"], "updated_at");
        let s = Section::parse(&json!({"id":"section-1","name":"Design"})).unwrap();
        s.filter().apply(&mut p);
        assert_eq!(
            p,
            json!({"currentAccountOnly":true,"sortKey":"section_position","sortDirection":"asc","sectionId":"section-1"})
        );
    }
    #[test]
    fn section_rows_follow_backend_order_without_mixing_products_or_other_pins() {
        let mut b = inbox::Inbox {
            scope: Some(Filter {
                id: Some("a".into()),
                name: "Drafts".into(),
            }),
            codex: vec![
                json!({"id":"first","name":"Sketch","section":{"id":"a"},"updatedAt":1}),
                json!({"id":"outside","name":"Other","section":{"id":"b"}}),
                json!({"id":"second","name":"Plan","section":{"id":"a"},"updatedAt":100}),
                json!({"id":"third","name":"Standalone","section":null}),
            ],
            catalog: vec![json!({"id":"web","name":"Web"})],
            limit: 40,
            ..Default::default()
        };
        b.pins.set(false, "second", true).unwrap();
        b.pins.rows.insert(
            "other-pin".into(),
            json!({"id":"other-pin","name":"Other","section":{"id":"a"}}),
        );
        let ids = |b: &mut inbox::Inbox| {
            b.merge()
                .into_iter()
                .map(|r| r["id"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&mut b), ["first", "second"]);
        b.query = "plan".into();
        assert_eq!(ids(&mut b), ["second"]);
        b.query.clear();
        b.scope = Some(Filter::unfiled());
        assert_eq!(ids(&mut b), ["third"]);
        b.scope = None;
        assert_eq!(ids(&mut b).len(), 6);
    }
    #[test]
    fn moving_and_renaming_keep_stable_ids_and_appearance() {
        let s = Section::parse(&json!({"id":"s","name":"Before","appearance":{"color":"orange"}}))
            .unwrap();
        let (name, p) = Op::Rename(s, "After".into()).rpc();
        assert_eq!(name, "threadSection/update");
        assert_eq!(
            p,
            json!({"sectionId":"s","appearance":{"color":"orange"},"name":"After"})
        );
        let (name, p) = Op::Move {
            thread: "one".into(),
            destination: Some("s".into()),
            before: Some("two".into()),
        }
        .rpc();
        assert_eq!(name, "thread/section/move");
        assert_eq!(
            p,
            json!({"threadId":"one","sectionId":"s","beforeThreadId":"two"})
        );
        let (_, p) = Op::Move {
            thread: "one".into(),
            destination: None,
            before: None,
        }
        .rpc();
        assert_eq!(p.get("sectionId"), Some(&Value::Null));
        assert!(valid_name("🍊 Przegląd"));
        assert!(!valid_name("  "));
        assert!(!valid_name("Line\nbreak"));
        assert!(!valid_name(&"a".repeat(97)));
        assert!(Section::parse(&json!({"id":"../../","name":"Other"})).is_none());
    }
}
