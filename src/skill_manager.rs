//! Explicit skill management scoped to the current folder. A change targets
//! one path in the user's shared Codex profile. Always re-list that exact
//! path before a confirmed change and check the effective state afterwards.
mod catalog;
mod dialog;

use crate::{Client, Event, Phase, Request as Rpc, emit};
use catalog::{Catalog, Skill, blocked_plugins};
use dialog::Dialog;
use gtk::prelude::*;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    Close(u64),
    Filter(u64),
    Refresh(u64),
    Select(u64, usize),
    Attach(u64, usize),
    Toggle(u64, usize),
    Confirm(u64, usize),
}

pub struct Request {
    serial: u64,
    query: Query,
}
enum Query {
    Plugins(Intent),
    List(Intent, HashSet<String>),
    Write(Box<Skill>),
}

enum Intent {
    Browse,
    Attach(Box<Skill>),
    Check(Box<Skill>),
    Verify(Box<Skill>, bool),
}

#[derive(Default)]
pub struct State(Option<Session>);
impl State {
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

struct Session {
    root: String,
    login: u64,
    epoch: u64,
    dialog: Dialog,
    serial: u64,
    loading: bool,
    catalog: Catalog,
    selected: Option<usize>,
    confirming: bool,
    notice: &'static str,
}

impl Session {
    fn render(&mut self) {
        if self.loading {
            return;
        }
        self.selected = self.dialog.render(
            &self.catalog,
            self.serial,
            self.selected,
            self.confirming,
            self.notice,
        );
    }
    fn matches(&self, id: u64, i: usize) -> bool {
        !self.loading
            && self.serial == id
            && self.selected == Some(i)
            && i < self.catalog.skills.len()
    }
    fn finish(&mut self, text: &'static str) {
        self.notice = text;
        self.loading = false;
        self.confirming = false;
        self.render();
    }
}

impl Client {
    fn skill_session_valid(&self) -> bool {
        self.foreground
            && self.ready
            && !self.web.active
            && self.active.skills.0.as_ref().is_some_and(|s| {
                s.epoch == self.tasks.navigation
                    && s.login == self.login
                    && self.active.path == s.root
                    && s.dialog.window.is_visible()
            })
    }
    fn skill_query(&mut self, query: Query) {
        let s = self.active.skills.0.as_mut().unwrap();
        let paths = (!s.root.is_empty()).then_some(&s.root);
        let (method, args) = match &query {
            Query::Plugins(_) => ("plugin/installed", json!({"cwds":paths.as_slice()})),
            Query::List(_, _) => (
                "skills/list",
                json!({"cwds":paths.as_slice(),"forceReload":true}),
            ),
            Query::Write(expected) => {
                let Some(change) = expected.change() else {
                    return;
                };
                ("skills/config/write", change)
            }
        };
        s.serial = self.serial + 1;
        s.loading = true;
        s.confirming = false;
        let serial = s.serial;
        s.dialog.busy(match &query {
            Query::Write(_) => "Saving the profile setting…",
            Query::Plugins(Intent::Verify(..)) | Query::List(Intent::Verify(..), _) => {
                "Verifying the saved setting…"
            }
            Query::Plugins(Intent::Browse) | Query::List(Intent::Browse, _) => {
                "Reading installed skills…"
            }
            _ => "Checking the current skill…",
        });
        self.request(Rpc::Skills(Request { serial, query }), method, args);
    }
    pub fn skill_action(&mut self, a: Action) {
        if let Action::Open = a {
            if !self.foreground || self.web.active {
                return;
            }
            if !self.ready {
                self.ui
                    .message("Reconnect to Codex to manage skills.", true);
                return;
            }
            let dialog = Dialog::new(self, self.serial + 1);
            self.active.skills.0 = Some(Session {
                root: self.active.path.clone(),
                login: self.login,
                epoch: self.tasks.navigation,
                dialog,
                serial: 0,
                loading: false,
                catalog: Catalog::default(),
                selected: None,
                confirming: false,
                notice: "",
            });
            return self.skill_query(Query::Plugins(Intent::Browse));
        }
        if let Action::Close(id) = a {
            if self
                .active
                .skills
                .0
                .as_ref()
                .is_some_and(|s| s.dialog.id == id)
            {
                self.active.skills.reset();
            }
            return;
        }
        if !self.skill_session_valid() {
            self.active.skills.reset();
            return;
        }
        let s = self.active.skills.0.as_mut().unwrap();
        if s.loading {
            return;
        }
        match a {
            Action::Refresh(id) if s.dialog.id == id => {
                return self.skill_query(Query::Plugins(Intent::Browse));
            }
            Action::Filter(id) if s.dialog.id == id && !s.confirming => {
                s.selected = None;
                s.notice = "";
            }
            Action::Select(serial, i)
                if serial == s.serial && !s.confirming && i < s.catalog.skills.len() =>
            {
                s.selected = Some(i);
                s.notice = "";
            }
            Action::Toggle(serial, i) if s.matches(serial, i) && !s.catalog.skills[i].blocked => {
                s.confirming = !s.confirming;
                s.notice = "";
            }
            Action::Confirm(serial, i)
                if s.confirming && s.matches(serial, i) && !s.catalog.skills[i].blocked =>
            {
                let expected = Box::new(s.catalog.skills[i].clone());
                return self.skill_query(Query::Plugins(Intent::Check(expected)));
            }
            Action::Attach(serial, i)
                if !s.confirming
                    && s.matches(serial, i)
                    && s.catalog.skills[i].enabled
                    && !s.catalog.skills[i].blocked =>
            {
                let expected = Box::new(s.catalog.skills[i].clone());
                return self.skill_query(Query::Plugins(Intent::Attach(expected)));
            }
            _ => return,
        }
        s.render();
    }
    pub fn skill_reply(&mut self, req: Request, v: &Value) {
        if !self.skill_session_valid() {
            return;
        }
        let s = self.active.skills.0.as_mut().unwrap();
        if req.serial != s.serial || !s.loading {
            return;
        }
        let r = &v["result"];
        match req.query {
            Query::Plugins(intent) => {
                let blocked = blocked_plugins(r);
                self.skill_query(Query::List(intent, blocked));
            }
            Query::Write(skill) => {
                let ok = v["error"].is_null() && r["effectiveEnabled"] == !skill.enabled;
                self.ui.suggestions.reset();
                self.skill_query(Query::Plugins(Intent::Verify(skill, ok)));
            }
            Query::List(intent, blocked) => {
                let Some(catalog) = Catalog::parse(r, &s.root, &blocked) else {
                    s.catalog = Catalog::default();
                    s.selected = None;
                    s.finish("Cannot verify installed skills. Refresh to try again.");
                    return;
                };
                s.selected = s
                    .selected
                    .and_then(|i| s.catalog.skills.get(i))
                    .and_then(|row| catalog.find(&row.path));
                s.catalog = catalog;
                match intent {
                    Intent::Browse => s.finish(""),
                    Intent::Check(skill) if s.catalog.current(&skill) => {
                        self.skill_query(Query::Write(skill))
                    }
                    Intent::Attach(skill) if s.catalog.current(&skill) && skill.enabled => {
                        if !matches!(self.active.phase, Phase::Idle | Phase::Running)
                            || !self.ui.prompt.is_editable()
                        {
                            s.finish("Wait until the composer is ready.");
                        } else if !self.ui.attachments.skill(&skill.name, &skill.path) {
                            s.finish("Wait for pending attachments or remove a file before adding a skill.");
                        } else {
                            self.active.skills.reset();
                            self.ui.prompt.grab_focus();
                            emit(&self.active.tx, Event::Edit);
                        }
                    }
                    Intent::Check(_) | Intent::Attach(_) => {
                        s.finish("The skill changed. Check its current details and try again.")
                    }
                    Intent::Verify(mut skill, ok) => {
                        skill.enabled = !skill.enabled;
                        s.finish(if !ok || !s.catalog.current(&skill) {
                            "Could not confirm the change. Showing the current server settings."
                        } else if skill.enabled {
                            "Skill enabled for this Codex profile."
                        } else {
                            "Skill disabled. Existing draft attachments are unchanged."
                        });
                    }
                }
            }
        }
    }
}
