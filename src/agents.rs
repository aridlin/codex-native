//! Read-only inspection of spawned threads. Never resume a child or send
//! a turn while inspecting it. The parent owns steering and approvals.
mod dialog;
use crate::{
    Client, Event, Request as Rpc, Sender, emit, inbox, press,
    transcript::{items, string},
    ui,
};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};

fn clean(s: &str, limit: usize) -> String {
    let mut chars = s.trim().chars();
    let mut out: String = chars
        .by_ref()
        .take(limit)
        .map(|c| match c {
            '\t' | '\n' => c,
            c if c.is_control() => ' ',
            _ => c,
        })
        .collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}
fn line(v: &Value) -> String {
    clean(string(v), 240).replace(['\n', '\t'], " ")
}
fn child_id<'a>(item: &'a Value, parent: &str) -> Option<&'a str> {
    let child = match string(&item["type"]) {
        "subAgentActivity" => item["agentThreadId"].as_str()?,
        "collabAgentToolCall"
            if item["tool"] == "spawnAgent"
                && item["status"] == "completed"
                && item["senderThreadId"] == parent =>
        {
            item["receiverThreadIds"].as_array()?.first()?.as_str()?
        }
        _ => return None,
    };
    (inbox::valid_id(child) && inbox::valid_id(parent) && child != parent).then_some(child)
}

// Keep the child association for late completion events even after leaving
// the parent page. Without it the client announces a nonexistent Recent row.
#[derive(Default)]
pub struct Children(VecDeque<String>);
impl Children {
    fn insert(&mut self, id: &str) {
        if !self.contains(id) {
            if self.0.len() >= 1024 {
                self.0.pop_front();
            }
            self.0.push_back(id.to_owned());
        }
    }
    fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|a| a == id)
    }
}

#[derive(Default)]
pub struct Inline {
    agents: HashSet<String>,
    header: Option<(gtk::Label, gtk::Label)>,
    first_task: Option<String>,
    failed: bool,
}
impl Inline {
    pub fn update(&mut self, rows: &gtk::Box, tx: &Sender, item: &Value) {
        let id = string(&item["agentThreadId"]);
        let failed = item["tool"] == "spawnAgent" && item["status"] == "failed";
        let spawn = item["tool"] == "spawnAgent" && item["status"] == "completed";
        if !spawn && !failed && item["type"] != "subAgentActivity" {
            return;
        }
        if inbox::valid_id(id) {
            self.agents.insert(id.into());
        }
        if spawn {
            for id in items(&item["receiverThreadIds"])
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| inbox::valid_id(id))
            {
                self.agents.insert(id.into());
            }
        }
        let count = self.agents.len();
        if count == 0 && !failed {
            return;
        }
        self.failed |= failed;
        if self.first_task.is_none() && !failed {
            let task = line(&item["prompt"]);
            if !task.is_empty() {
                self.first_task = Some(task);
            }
        }
        let (label, hint) = self.header.get_or_insert_with(|| {
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            bar.set_margin_start(12);
            let name = ui::label("", "section");
            bar.append(&name);
            let hint = ui::short("");
            hint.add_css_class("minor");
            bar.append(&hint);
            bar.append(&ui::label("Inspect  ›", "action"));
            let button = gtk::Button::new();
            press::key(&button, &bar, press::Style::Field);
            let t = tx.clone();
            button.connect_clicked(move |_| emit(&t, Event::Agents(Action::Open)));
            button.set_tooltip_text(Some("Inspect this chat’s agents  ·  Ctrl+Shift+B"));
            rows.append(&button);
            (name, hint)
        });
        hint.set_label(if self.failed {
            "An agent could not start"
        } else if count > 1 {
            "Delegated tasks"
        } else {
            self.first_task.as_deref().unwrap_or("Delegated task")
        });
        label.set_label(&match count {
            0 => "AGENTS".into(),
            1 => "1 AGENT".into(),
            n => format!("{n} AGENTS"),
        });
    }
}

#[derive(Clone, Debug)]
struct Agent {
    id: String,
    name: String,
    model: String,
    status: &'static str,
    task: String,
}
impl Agent {
    fn parse(row: &Value, parent: &str) -> Option<Self> {
        let id = string(&row["id"]);
        let spawn = &row["source"]["subAgent"]["thread_spawn"];
        if !inbox::valid_id(id)
            || id == parent
            || spawn["parent_thread_id"] != parent
            || (!row["parentThreadId"].is_null() && row["parentThreadId"] != parent)
        {
            return None;
        }
        let name = [
            &row["agentNickname"],
            &spawn["agent_nickname"],
            &spawn["agent_path"],
            &row["name"],
            &row["agentRole"],
        ]
        .into_iter()
        .map(line)
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Agent {}", &id[id.len().saturating_sub(6)..]));
        let status = match string(&row["status"]["type"]) {
            "active" => "Working",
            "idle" => "Idle",
            "systemError" => "Error",
            "notLoaded" => "Unloaded",
            _ => "Unknown",
        };
        let model = [line(&row["model"]), line(&row["reasoningEffort"])]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        Some(Self {
            id: id.into(),
            name,
            model,
            status,
            task: line(&row["preview"]),
        })
    }
}
#[derive(Clone, Copy)]
pub enum Step {
    Previous,
    Next,
    Refresh,
    Inspect(usize),
    Back,
    Close,
    Timeout(u64),
}
pub enum Action {
    Open,
    Do(u64, Step),
}
pub struct Request {
    serial: u64,
}
#[derive(Default)]
struct Pages {
    cursors: Vec<String>,
    next: Option<String>,
}
impl Pages {
    fn cursor(&self) -> Option<&str> {
        self.cursors.last().map(String::as_str)
    }
    fn accept(&mut self, r: &Value) {
        self.next = r["nextCursor"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 8192
                    && self.cursors.len() < 512
                    && !self.cursors.iter().any(|c| c == s)
            })
            .map(str::to_owned);
    }
    fn navigate(&mut self, step: Step) -> bool {
        match step {
            Step::Previous => self.cursors.pop().is_some(),
            Step::Next => self.next.take().is_some_and(|s| {
                self.cursors.push(s);
                true
            }),
            Step::Refresh => true,
            _ => false,
        }
    }
}
struct Detail {
    agent: Agent,
    pages: Pages,
}
struct Session {
    parent: String,
    generation: u64,
    busy: Option<u64>,
    page: Pages,
    rows: Vec<Agent>,
    detail: Option<Detail>,
    dialog: dialog::Dialog,
}
#[derive(Default)]
pub struct State(Option<Session>);
impl State {
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

impl Client {
    pub fn agent_notification(&mut self, m: &str, p: &Value) -> bool {
        let id = string(&p["threadId"]);
        if m == "item/completed"
            && let Some(child) = child_id(&p["item"], id)
        {
            self.children.insert(child);
            if let Some(s) = &self.active.agents.0
                && s.parent == id
            {
                s.dialog.changed();
            }
        }
        if !matches!(m, "turn/completed" | "turn/started" | "item/completed")
            || self.active.id.as_deref() == Some(id)
            || !self.children.contains(id)
        {
            return false;
        }
        if let Some(s) = &self.active.agents.0
            && s.rows.iter().any(|a| a.id == id)
        {
            s.dialog.changed();
        }
        m == "turn/completed"
    }
    pub fn agents_open(&mut self) {
        if !self.foreground || self.web.active {
            return;
        }
        let Some(id) = self
            .active
            .id
            .as_deref()
            .filter(|id| self.ready && inbox::valid_id(id))
        else {
            self.ui
                .message("Open a connected Codex chat to inspect agents.", false);
            return;
        };
        let generation = self.serial + 1;
        let s = Session {
            parent: id.into(),
            generation,
            busy: None,
            page: Pages::default(),
            rows: vec![],
            detail: None,
            dialog: dialog::Dialog::new(self, generation),
        };
        self.active.agents.0 = Some(s);
        self.agents_fetch();
    }
    fn agents_fetch(&mut self) {
        let Some(s) = &mut self.active.agents.0 else {
            return;
        };
        let serial = self.serial + 1;
        s.busy = Some(serial);
        s.dialog.loading();
        let (method, args) = if let Some(d) = &s.detail {
            (
                "thread/turns/list",
                json!({"threadId":d.agent.id,"cursor":d.pages.cursor(),
                "sortDirection":"desc","itemsView":"full","deferImages":true,"limit":5}),
            )
        } else {
            (
                "thread/list",
                json!({"parentThreadId":s.parent,"sourceKinds":["subAgentThreadSpawn"],
                "currentAccountOnly":true,"modelProviders":[],"limit":24,"cursor":s.page.cursor(),
                "sortKey":"updated_at","archived":false}),
            )
        };
        let generation = s.generation;
        self.request(Rpc::Agents(Request { serial }), method, args);
        let t = self.active.tx.clone();
        glib::timeout_add_seconds_local_once(15, move || {
            emit(
                &t,
                Event::Agents(Action::Do(generation, Step::Timeout(serial))),
            )
        });
    }
    pub fn agents_action(&mut self, a: Action) {
        let Action::Do(g, step) = a else {
            return self.agents_open();
        };
        let Some(s) = &mut self.active.agents.0 else {
            return;
        };
        if s.generation != g {
            return;
        }
        if matches!(step, Step::Close) {
            self.active.agents.reset();
            return;
        }
        if !self.ready || !self.foreground || self.active.id.as_ref() != Some(&s.parent) {
            return;
        }
        if let Step::Timeout(n) = step {
            if s.busy == Some(n) {
                s.busy = None;
                s.dialog.error(s.detail.is_some());
            }
            return;
        }
        if s.busy.is_some() {
            return;
        }
        match step {
            Step::Back => {
                s.detail = None;
            }
            Step::Inspect(i) if s.detail.is_none() => {
                let Some(a) = s.rows.get(i) else { return };
                s.detail = Some(Detail {
                    agent: a.clone(),
                    pages: Pages::default(),
                });
            }
            _ => {
                let pages = s.detail.as_mut().map_or(&mut s.page, |d| &mut d.pages);
                if !pages.navigate(step) {
                    return;
                }
            }
        }
        self.agents_fetch()
    }
    pub fn agents_reply(&mut self, req: Request, v: &Value) {
        let Some(s) = &mut self.active.agents.0 else {
            return;
        };
        if s.busy != Some(req.serial)
            || self.active.id.as_ref() != Some(&s.parent)
            || !self.foreground
        {
            return;
        }
        s.busy = None;
        let r = &v["result"];
        let Some(data) = r["data"].as_array().filter(|_| v["error"].is_null()) else {
            s.dialog.error(s.detail.is_some());
            return;
        };
        if let Some(d) = &mut s.detail {
            d.pages.accept(r);
            s.dialog.history(d, data);
        } else {
            s.page.accept(r);
            s.rows = data
                .iter()
                .take(24)
                .filter_map(|row| Agent::parse(row, &s.parent))
                .collect();
            for a in &s.rows {
                self.children.insert(&a.id);
            }
            s.dialog.list(&s.rows, &s.page);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_child_of_this_parent_can_be_inspected() {
        let mut row = json!({"id":"agent-1","name":"Folder layout","agentNickname":"Tess",
            "source":{"subAgent":{"thread_spawn":{"parent_thread_id":"one"}}},
            "parentThreadId":"one","status":{"type":"active"}});
        let a = Agent::parse(&row, "one").unwrap();
        assert_eq!((a.name.as_str(), a.status), ("Tess", "Working"));
        assert!(Agent::parse(&row, "two").is_none());
        row["parentThreadId"] = json!("two");
        assert!(Agent::parse(&row, "one").is_none());
        row["parentThreadId"] = Value::Null;
        row["id"] = json!("one");
        assert!(Agent::parse(&row, "one").is_none());
        row["id"] = json!("agent-1");
        row["source"] = json!("cli");
        assert!(Agent::parse(&row, "one").is_none());
    }
    #[test]
    fn spawn_identity_is_distinct_from_handoff_and_wait() {
        let mut spawn = json!({"type":"collabAgentToolCall","tool":"spawnAgent","status":"completed",
            "senderThreadId":"parent","receiverThreadIds":["child"]});
        assert_eq!(child_id(&spawn, "parent"), Some("child"));
        assert_eq!(child_id(&spawn, "other"), None);
        spawn["status"] = json!("failed");
        assert_eq!(child_id(&spawn, "parent"), None);
        spawn["status"] = json!("completed");
        spawn["tool"] = json!("wait");
        assert_eq!(child_id(&spawn, "parent"), None);
        let activity = json!({"type":"subAgentActivity","agentThreadId":"child","kind":"started"});
        assert_eq!(child_id(&activity, "parent"), Some("child"));
        assert_eq!(child_id(&activity, "child"), None);
    }
    #[test]
    fn cursors_keep_list_and_transcript_separate() {
        let mut pages = Pages::default();
        assert!(!pages.navigate(Step::Next));
        pages.accept(&json!({"nextCursor":"older"}));
        assert!(pages.navigate(Step::Next));
        assert_eq!(pages.cursor(), Some("older"));
        pages.accept(&json!({"nextCursor":"older"}));
        assert!(!pages.navigate(Step::Next));
        assert!(pages.navigate(Step::Previous));
        assert_eq!(pages.cursor(), None);
        assert!(!pages.navigate(Step::Previous));
    }
}
