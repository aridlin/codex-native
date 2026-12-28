//! An overview of work already in this window. Opening it does not resume a
//! thread, acknowledge a notification, answer a request or poll the server.
mod dialog;

use crate::{
    Client, Conversation, Phase, inbox,
    transcript::{string, title},
};
use std::collections::HashSet;

#[derive(Default)]
pub struct State {
    generation: u64,
    panel: Option<dialog::Panel>,
}
impl State {
    pub fn close(&mut self) {
        self.panel.take();
    }
    pub fn delivered(&self, token: u64, ok: bool) {
        if let Some(p) = &self.panel {
            p.delivered(token, ok);
        }
    }
}

pub(crate) enum Delivery {
    Queued(bool),
    Sending(u64),
}

pub enum Action {
    Open,
    Close(u64),
    Visit(u64, bool, String),
    Interrupt(u64, Target),
    Message(u64, Target, String, bool),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Target {
    page: u64,
    thread: String,
    turn: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Activity {
    questions: usize,
    approvals: usize,
    deferred: usize,
    queued: usize,
    paused: bool,
    interrupted: bool,
    busy: bool,
    sending: bool,
}

impl Activity {
    fn waiting(&self) -> bool {
        self.questions + self.approvals > 0
    }
    fn needs_input(&self) -> bool {
        self.waiting() || self.deferred > 0 || self.interrupted || self.paused
    }
    fn stage(&self, task: &Conversation) -> &'static str {
        if self.questions > 0 {
            "QUESTION"
        } else if self.approvals > 0 {
            "APPROVAL"
        } else if task.phase == Phase::Stopping {
            "STOPPING"
        } else if task.handoff.is_some() {
            "FINISHING"
        } else if task.phase == Phase::Loading {
            "LOADING"
        } else if task.phase == Phase::Starting {
            "STARTING"
        } else if task.goal.running() {
            "GOAL"
        } else if self.busy {
            "RUNNING"
        } else if self.interrupted {
            "CHECK"
        } else if self.deferred > 0 {
            "DEFERRED"
        } else if self.paused {
            "PAUSED"
        } else if self.queued > 0 {
            "QUEUED"
        } else {
            "IDLE"
        }
    }
    fn details(&self) -> Vec<String> {
        let mut info = Vec::new();
        for (n, kind) in [(self.questions, "question"), (self.approvals, "approval")] {
            if n > 0 {
                info.push(format!("{n} {kind}{}", if n > 1 { "s" } else { "" }));
            }
        }
        if self.deferred > 0 {
            info.push(format!("{} deferred", self.deferred));
        }
        if self.sending {
            info.push("Sending…".into());
        }
        if self.queued > 0 {
            info.push(format!(
                "{} queued{}",
                self.queued,
                if self.paused { " (paused)" } else { "" }
            ));
        }
        info
    }
}

#[derive(Clone, PartialEq)]
struct Row {
    web: bool,
    id: String,
    name: String,
    stage: &'static str,
    details: String,
    activity: Activity,
    unread: bool,
    target: Option<Target>,
    message: bool,
}
impl Row {
    fn rank(&self) -> u8 {
        if self.activity.waiting() {
            0
        } else if self.activity.needs_input() {
            1
        } else if self.activity.busy || self.activity.queued > 0 {
            2
        } else if self.unread {
            3
        } else {
            4
        }
    }
    fn matches(&self, filter: usize, query: &str) -> bool {
        let visible = match filter {
            1 => self.activity.needs_input(),
            2 => self.activity.busy,
            3 => self.unread,
            _ => true,
        };
        visible
            && (query.is_empty()
                || [&self.name, self.stage, &self.details]
                    .iter()
                    .any(|s| s.to_lowercase().contains(query)))
    }
}

fn target(task: &Conversation) -> Option<Target> {
    if task.phase != Phase::Running {
        return None;
    }
    Some(Target {
        page: task.tx.page,
        thread: task.id.clone()?,
        turn: task.stop_id()?.to_owned(),
    })
}

impl Client {
    fn board_rows(&self) -> Vec<Row> {
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        let current = (!self.web.active).then_some((&self.active, &self.ui.page));
        for (task, page) in current.into_iter().chain(self.other_pages()) {
            let Some(id) = task.id.as_deref() else {
                continue;
            };
            if !seen.insert((false, id)) {
                continue;
            }
            let (approvals, deferred) = task.reviews.counts();
            let queued = task.flow.count(id);
            let activity = Activity {
                questions: page.questions.count(),
                approvals,
                deferred,
                queued,
                paused: queued > 0 && !task.flow.armed(id),
                interrupted: task.interrupted,
                busy: task.phase != Phase::Idle || task.goal.running(),
                sending: task.flow.sending(),
            };
            let unread = self.active.receipts.unread(false, id);
            let mut details = activity.details();
            if unread {
                details.insert(0, "Unread".into());
            }
            if task.tx.page == self.active.tx.page {
                details.push("Current".into());
            }
            if task.incoming {
                details.push("Remote turn".into());
            }
            if task.code_review.is_some() {
                details.push("Code review".into());
            }
            if !task.active_model.is_empty() {
                details.push(task.active_model.clone());
            }
            if details.is_empty() {
                details.push("Codex".into());
            }
            let stage = activity.stage(task);
            rows.push(Row {
                web: false,
                id: id.into(),
                name: page.title.text().into(),
                stage: if unread && stage == "IDLE" {
                    "UNREAD"
                } else {
                    stage
                },
                details: details.join("  ·  "),
                activity,
                unread,
                target: target(task),
                message: !task.incoming
                    && !task.compacting
                    && task.code_review.is_none()
                    && task.handoff.is_none()
                    && task.turn.is_some(),
            });
        }
        // Only include history already loaded by this account. Never scan
        // archives, open an external conversation or query a hidden folder.
        if !self.inbox.archived {
            for chat in &self.chats {
                let (web, id) = (inbox::web(chat), string(&chat["id"]));
                if !id.is_empty() && seen.insert((web, id)) && self.active.receipts.unread(web, id)
                {
                    rows.push(Row {
                        web,
                        id: id.into(),
                        name: title(chat),
                        stage: "UNREAD",
                        details: if web { "ChatGPT" } else { "Codex" }.into(),
                        activity: Activity::default(),
                        unread: true,
                        target: None,
                        message: false,
                    });
                }
            }
        }
        rows.sort_by_key(Row::rank);
        rows
    }

    pub fn refresh_board(&self) {
        if let Some(panel) = &self.board.panel {
            panel.sync(self.board_rows());
        }
    }

    pub fn board_action(&mut self, action: Action) {
        if !self.foreground {
            return;
        }
        let current = |g| self.board.panel.is_some() && self.board.generation == g;
        match action {
            Action::Open => {
                self.board.generation += 1;
                self.board.panel = Some(dialog::Panel::open(self, self.board.generation));
                self.refresh_board();
            }
            Action::Close(g) if current(g) => self.board.close(),
            Action::Visit(g, web, id) if current(g) => {
                if !self.board_rows().iter().any(|r| r.web == web && r.id == id) {
                    return;
                }
                if self.web.active == web
                    && (if web { &self.web.id } else { &self.active.id }).as_ref() == Some(&id)
                {
                    self.active.receipts.revisit(web, Some(&id));
                }
                self.reveal(web, &id, None);
                if !web && !self.web.active && self.active.id.as_ref() == Some(&id) {
                    self.ui.questions.focus();
                }
            }
            Action::Message(g, requested, text, queue) if current(g) => {
                if !self
                    .board
                    .panel
                    .as_ref()
                    .is_some_and(|p| p.submitting(&requested))
                {
                    return;
                }
                let total = self
                    .active
                    .flow
                    .bytes(None)
                    .saturating_add(self.other_queue_bytes());
                let mut result = Err("That turn ended or changed. Nothing was sent.");
                let submit = |c: &mut Client| {
                    if target(&c.active).as_ref() == Some(&requested) {
                        result = c.task_message(text, queue, total);
                    }
                };
                if self.active.tx.page == requested.page {
                    submit(self);
                } else {
                    self.with_hidden(requested.page, submit);
                }
                if let Some(panel) = &self.board.panel {
                    panel.submitted(result);
                }
            }
            Action::Interrupt(g, requested) if current(g) && self.ready => {
                // A confirmation can outlive a turn or even its entire page.
                // Never reinterpret it as permission to stop the next turn.
                let stop = |c: &mut Client| {
                    if target(&c.active).as_ref() == Some(&requested) {
                        c.interrupt();
                        c.sync();
                    }
                };
                if self.active.tx.page == requested.page {
                    stop(self);
                } else {
                    self.with_hidden(requested.page, stop);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(activity: Activity, unread: bool) -> Row {
        Row {
            web: false,
            id: "sample".into(),
            name: "Testing".into(),
            stage: "RUNNING",
            details: activity.details().join("  ·  "),
            activity,
            unread,
            target: None,
            message: false,
        }
    }

    #[test]
    fn blocking_questions_and_approvals_sort_before_retries_and_pauses() {
        let q = row(
            Activity {
                questions: 1,
                busy: true,
                ..Activity::default()
            },
            false,
        );
        let a = row(
            Activity {
                approvals: 1,
                busy: true,
                ..Activity::default()
            },
            false,
        );
        let late = row(
            Activity {
                deferred: 2,
                busy: true,
                ..Activity::default()
            },
            false,
        );
        let held = row(
            Activity {
                queued: 3,
                paused: true,
                ..Activity::default()
            },
            false,
        );
        let active = row(
            Activity {
                busy: true,
                ..Activity::default()
            },
            false,
        );
        assert!(q.rank() < late.rank() && a.rank() < held.rank());
        for r in [q, a, late, held] {
            assert!(r.matches(1, "") && r.rank() < active.rank());
        }
        assert!(!active.matches(1, ""));
    }

    #[test]
    fn unread_and_activity_filters_overlap_and_search_queue_details() {
        let running = row(
            Activity {
                queued: 2,
                busy: true,
                ..Activity::default()
            },
            true,
        );
        assert!(running.matches(2, "testing"));
        assert!(running.matches(3, "2 queued"));
        assert!(!running.matches(3, "paused"));
        assert!(!running.matches(1, "testing"));
    }
}
