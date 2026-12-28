//! A reviewed selection is a snapshot, not a set of sidebar row indices.
//! Send one change at a time. Never replay a mutation on timeout or reconnect.
use super::{Client, Edit, Event, Phase, Request as Change, Rpc, Target, emit, inbox, string};
use crate::receipts::Mark;
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::{collections::VecDeque, rc::Rc, time::Duration};

mod panel;
use panel::Sheet;

pub enum Action {
    Open,
    Begin(u64),
    Close(u64),
    Timeout(u64),
}

pub fn open() -> Event {
    Event::Select(Action::Open)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Archive,
    Restore,
    Read,
    Unread,
}
impl Mode {
    fn verb(self) -> &'static str {
        match self {
            Self::Archive => "Archive",
            Self::Restore => "Restore",
            Self::Read => "Mark read",
            Self::Unread => "Mark unread",
        }
    }
    fn moving(self) -> bool {
        matches!(self, Self::Archive | Self::Restore)
    }
}

struct Entry {
    id: String,
    name: String,
    web: bool,
    updated: i64,
    target: Option<Target>,
    mark: Mark,
    unread: bool,
    protected: Option<&'static str>,
}

impl Entry {
    fn capture(c: &Client, row: &Value) -> Option<Self> {
        let id = string(&row["id"]);
        if !inbox::valid_id(id) {
            return None;
        }
        let web = inbox::web(row);
        let target = Target::new(c.login, c.inbox.archived, row);
        Some(Self {
            id: id.into(),
            web,
            name: inbox::full_name(row),
            updated: inbox::when(row),
            mark: c.active.receipts.toggle(c.login, web, id),
            unread: c.active.receipts.unread(web, id),
            // Sidebar rows omit status and may be local drafts. Only a
            // matching saved thread can be selected for archive or restore.
            protected: target
                .as_ref()
                .and_then(|t| match t.current(c.login, &c.inbox) {
                    Some(saved) => c.archive_blocker(t, saved).map(Blocker::label),
                    None => Some("Not saved"),
                }),
            target,
        })
    }

    fn reason(&self, mode: Mode) -> Option<&'static str> {
        match mode {
            Mode::Archive | Mode::Restore if self.web => Some("Codex only"),
            Mode::Archive | Mode::Restore => self.protected,
            Mode::Read if !self.unread => Some("Already read"),
            Mode::Unread if self.unread => Some("Already unread"),
            _ => None,
        }
    }

    fn current(&self, c: &Client, mode: Mode) -> bool {
        if self.reason(mode).is_some() || !c.ready || c.management_request().is_some() {
            return false;
        }
        let Some(row) = c
            .chats
            .iter()
            .find(|r| r["id"] == self.id && inbox::web(r) == self.web)
        else {
            return false;
        };
        if inbox::when(row) != self.updated || inbox::full_name(row) != self.name {
            return false;
        }
        if mode.moving() {
            return self.target.as_ref().is_some_and(|t| {
                t.archived == (mode == Mode::Restore)
                    && t.current(c.login, &c.inbox).is_some_and(|saved| {
                        inbox::when(saved) == self.updated && c.archive_blocker(t, saved).is_none()
                    })
            });
        }
        !c.inbox.archived
            && self.mark == c.active.receipts.toggle(c.login, self.web, &self.id)
            && (self.web
                || !c
                    .pending
                    .values()
                    .any(|r| matches!(r, Rpc::Read(m) if m.for_thread(&self.id))))
    }

    fn change(&self, mode: Mode) -> Option<Change> {
        let target = self.target.clone()?;
        let edit = match (mode, target.archived) {
            (Mode::Archive, false) => Edit::Archive,
            (Mode::Restore, true) => Edit::Restore,
            _ => return None,
        };
        Some(Change { target, edit })
    }
}

fn saved_matches(t: &Target, updated: i64, row: &Value) -> bool {
    super::branch_source(t, row).is_ok()
        && inbox::when(row) == updated
        && inbox::full_name(row) == t.name
        && row["archived"].as_bool().is_none_or(|a| a == t.archived)
}

#[derive(Clone, Copy)]
enum Step {
    Check,
    Save,
    Mark,
}

pub struct Request {
    version: u64,
    step: Step,
}
struct Run {
    mode: Mode,
    todo: VecDeque<usize>,
    stopped: bool,
    applied: usize,
    skipped: usize,
    failed: usize,
}

#[derive(Default)]
pub struct State {
    version: u64,
    sheet: Option<Rc<Sheet>>,
    run: Option<Run>,
}

impl State {
    pub fn reset(&mut self) {
        self.version += 1;
        self.run = None;
        if let Some(sheet) = self.sheet.take() {
            sheet.window.destroy();
        }
    }
    fn record(&mut self, result: Outcome) {
        let (Some(sheet), Some(run)) = (&self.sheet, &mut self.run) else {
            return;
        };
        if let Some(index) = run.todo.pop_front() {
            match result {
                Outcome::Applied => run.applied += 1,
                Outcome::Skipped => run.skipped += 1,
                Outcome::Unconfirmed => run.failed += 1,
            }
            sheet.record(index, result);
        }
    }
}
#[derive(Clone, Copy)]
enum Outcome {
    Applied,
    Skipped,
    Unconfirmed,
}
fn outcome(ok: bool) -> Outcome {
    if ok {
        Outcome::Applied
    } else {
        Outcome::Unconfirmed
    }
}

pub(super) enum Blocker {
    Active,
    Task,
    Draft,
    Pending,
}

impl Blocker {
    fn label(self) -> &'static str {
        match self {
            Self::Active => "In progress",
            Self::Task => "Open task",
            Self::Draft => "Draft",
            Self::Pending => "Draft or task",
        }
    }
}

impl Client {
    pub(super) fn archive_blocker(&self, target: &Target, row: &Value) -> Option<Blocker> {
        if row["status"]["type"] == "active" || self.has_background_task(&target.id) {
            return Some(Blocker::Active);
        }
        if self.current_target(target) {
            if self.active.phase != Phase::Idle
                || self.active.goal.running()
                || self.active.flow.queued(&target.id)
                || self.active.interrupted
            {
                return Some(Blocker::Task);
            }
            if self.draft_present() {
                return Some(Blocker::Draft);
            }
        }
        if self.has_other_work(&target.id) {
            return Some(Blocker::Pending);
        }
        None
    }

    pub fn batch_action(&mut self, action: Action) {
        match action {
            Action::Open => {
                if let Some(sheet) = &self.batch.sheet {
                    sheet.window.present();
                    return;
                }
                if !self.ready || !self.can_navigate() {
                    self.ui.message("Wait for the chat list to be ready.", true);
                    return;
                }
                let mut seen = std::collections::HashSet::new();
                let entries = self
                    .chats
                    .iter()
                    .filter(|row| self.recent_match(row))
                    .filter_map(|row| Entry::capture(self, row))
                    .filter(|e| seen.insert((e.web, e.id.clone())))
                    .collect::<Vec<_>>();
                if entries.is_empty() {
                    self.ui
                        .message("No chats in this view. Try another filter.", false);
                    return;
                }
                self.batch.version += 1;
                self.batch.sheet = Some(Sheet::new(self, entries, self.batch.version));
            }
            Action::Begin(version) if version == self.batch.version && self.batch.run.is_none() => {
                let Some(sheet) = &self.batch.sheet else {
                    return;
                };
                let Some((mode, todo)) = sheet.confirmed() else {
                    return;
                };
                self.batch.run = Some(Run {
                    mode,
                    todo,
                    stopped: false,
                    applied: 0,
                    skipped: 0,
                    failed: 0,
                });
                self.batch_next();
            }
            Action::Close(version) if version == self.batch.version => {
                if let Some(run) = &mut self.batch.run {
                    run.stopped = true;
                    if let Some(sheet) = &self.batch.sheet {
                        sheet.stopping();
                    }
                } else {
                    self.batch.reset();
                }
            }
            Action::Timeout(id) if matches!(self.pending.get(&id), Some(Rpc::Batch(_))) => {
                if let Some(Rpc::Batch(op)) = self.pending.remove(&id)
                    && op.version == self.batch.version
                {
                    if let Some(run) = &mut self.batch.run {
                        run.stopped = true;
                    }
                    self.batch.record(Outcome::Unconfirmed);
                    self.batch_next();
                }
            }
            _ => {}
        }
    }

    fn batch_send(&mut self, step: Step, method: &str, params: Value) {
        let version = self.batch.version;
        let before = self.serial;
        self.request(Rpc::Batch(Request { version, step }), method, params);
        if before == self.serial {
            self.batch.reset();
            self.ui.message(
                "Codex disconnected. Refresh the list before trying again.",
                true,
            );
            return;
        }
        let (tx, id) = (self.active.tx.clone(), self.serial);
        glib::timeout_add_local_once(Duration::from_secs(12), move || {
            emit(&tx, Event::Select(Action::Timeout(id)))
        });
    }

    fn batch_next(&mut self) {
        let Some(sheet) = self.batch.sheet.clone() else {
            return;
        };
        while let Some(run) = &self.batch.run {
            let Some(&index) = run.todo.front().filter(|_| !run.stopped) else {
                sheet.finish(run);
                self.batch.run = None;
                self.render_list();
                self.list(false);
                return;
            };
            let mode = run.mode;
            let item = &sheet.entries[index];
            if !item.current(self, mode) {
                self.batch.record(Outcome::Skipped);
                continue;
            }
            sheet.progress(index, run.todo.len());
            if mode.moving() {
                self.batch_send(
                    Step::Check,
                    "thread/read",
                    json!({"threadId":item.id, "includeTurns":false}),
                );
                return;
            }
            if let Some(params) = item.mark.remote_params() {
                self.batch_send(Step::Mark, "thread/readState/update", params);
                return;
            }
            // Imported ChatGPT and older Codex histories use the exact same
            // session-only markers as their individual context menus.
            self.mark_chat(item.mark.clone());
            self.batch.record(outcome(
                self.active.receipts.unread(item.web, &item.id) == (mode == Mode::Unread),
            ));
        }
    }

    pub fn batch_reply(&mut self, req: Request, reply: &Value) {
        if req.version != self.batch.version || !self.ready {
            return;
        }
        let (Some(sheet), Some(run)) = (self.batch.sheet.clone(), &self.batch.run) else {
            return;
        };
        let Some(&index) = run.todo.front() else {
            return;
        };
        let item = &sheet.entries[index];
        let mode = run.mode;
        let result = &reply["result"];
        let ok = reply["error"].is_null() && result.is_object();
        let status = match req.step {
            Step::Check => {
                if run.stopped {
                    return self.batch_next();
                }
                if ok
                    && item.current(self, mode)
                    && let Some(change) = item.change(mode)
                    && saved_matches(&change.target, item.updated, &result["thread"])
                    && let Some((method, params)) = change.rpc()
                {
                    self.batch_send(Step::Save, method, params);
                    return;
                }
                if ok {
                    Outcome::Skipped
                } else {
                    Outcome::Unconfirmed
                }
            }
            Step::Save => {
                if let Some(change) = item.change(mode)
                    && change.succeeded(reply)
                {
                    self.moved(&change.target);
                    Outcome::Applied
                } else {
                    Outcome::Unconfirmed
                }
            }
            Step::Mark => {
                if ok {
                    self.read_reply(&item.mark, result);
                }
                outcome(
                    ok && !string(&result["readState"]["revision"]).is_empty()
                        && self.active.receipts.unread(false, &item.id) == (mode == Mode::Unread),
                )
            }
        };
        self.batch.record(status);
        self.batch_next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preflight_identifies_changed_and_active_chats() {
        let mut row = json!({"id":"thread-41","cwd":"/sample","name":"One","updatedAt":20,"status":{"type":"notLoaded"}});
        let target = Target::new(1, false, &row).unwrap();
        assert!(saved_matches(&target, 20, &row));
        for (field, invalid) in [
            ("id", json!("thread-42")),
            ("cwd", json!("/other")),
            ("name", json!("Two")),
            ("updatedAt", json!(21)),
            ("archived", json!(true)),
            ("ephemeral", json!(true)),
            ("product", json!("chatgpt")),
        ] {
            let mut other = row.clone();
            other[field] = invalid;
            assert!(!saved_matches(&target, 20, &other));
        }
        row["status"]["type"] = json!("active");
        assert!(!saved_matches(&target, 20, &row));
    }
}
