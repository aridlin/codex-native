//! Inline reviews are a separate app-server operation. They have no text,
//! skill or attachment input and must never consume the pending composer.
mod dialog;
mod repository;

use crate::{Client, Conversation, Event, Phase, Request, emit, string, ui};
use gtk::{gio, prelude::*};
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub enum Target {
    Changes,
    Base(String),
    Commit(String),
    Custom(String),
}

impl Target {
    fn request(&self, thread: &str) -> Value {
        let target = match self {
            Self::Changes => json!({"type":"uncommittedChanges"}),
            Self::Base(branch) => json!({"type":"baseBranch","branch":branch}),
            Self::Commit(sha) => json!({"type":"commit","sha":sha}),
            Self::Custom(instructions) => json!({"type":"custom","instructions":instructions}),
        };
        json!({"threadId":thread,"delivery":"inline","target":target})
    }
}
pub enum Action {
    Open,
    Folder(u64, String, Option<String>),
    Start {
        epoch: u64,
        path: String,
        target: Target,
        command: Option<String>,
    },
}

pub struct Job {
    target: Target,
    command: Option<String>,
    child: Option<String>,
    exit: Option<Value>,
    answered: bool,
    stop_requested: bool,
}
impl Job {
    fn new(target: Target, command: Option<String>) -> Self {
        Self {
            target,
            command,
            child: None,
            exit: None,
            answered: false,
            stop_requested: false,
        }
    }
    pub fn title(&self) -> String {
        match &self.target {
            Target::Changes => "Review current changes".into(),
            Target::Base(name) => format!("Review against {name}"),
            Target::Commit(id) => {
                format!("Review commit {}", id.chars().take(12).collect::<String>())
            }
            Target::Custom(text) => format!("Review · {}", text.lines().next().unwrap_or_default()),
        }
        .chars()
        .take(80)
        .collect()
    }
    pub fn defer(&mut self, item: &Value) -> bool {
        // The server normally emits both an exit summary and a formatted
        // answer. On interruption the answer contains the useful explanation.
        if item["type"] == "exitedReviewMode" {
            self.exit = Some(item.clone());
            return true;
        }
        if item["type"] == "agentMessage" && !string(&item["text"]).is_empty() {
            self.answered = true;
        }
        false
    }
    pub fn fallback(&mut self, turn: &Value) -> Option<Value> {
        if self.answered {
            return None;
        }
        crate::items(&turn["items"])
            .iter()
            .rev()
            .find(|i| i["type"] == "agentMessage" && !string(&i["text"]).is_empty())
            .cloned()
            .or_else(|| self.exit.take())
    }
    pub fn stopping(&mut self) {
        self.stop_requested = true;
    }
}
impl Conversation {
    pub fn stop_id(&self) -> Option<&str> {
        self.code_review
            .as_ref()
            .and_then(|job| job.child.as_deref())
            .or(self.turn.as_deref())
    }
}
impl Client {
    fn review_available(&self) -> bool {
        if self.web.active || !self.foreground || !self.ready {
            return false;
        }
        if self.active.phase != Phase::Idle
            || self.branching_current()
            || self.active.goal.active()
            || self.active.goal.busy()
        {
            self.ui.message(
                "Finish this turn or pause the goal before starting a review.",
                true,
            );
            return false;
        }
        if self.active.proposal.is_some() {
            self.ui.message(
                "Send or remove the attached plan before starting a review.",
                true,
            );
            return false;
        }
        if self.blocked() {
            self.ui.message(self.budget_notice(), true);
            return false;
        }
        true
    }
    pub fn code_review_open(&self, seed: Option<String>) {
        if !self.review_available() {
            return;
        }
        if self.active.path.is_empty() {
            if self.active.id.is_some() {
                self.ui.message("This chat has no project folder.", true);
                return;
            }
            let tx = self.active.tx.clone();
            let epoch = self.tasks.navigation;
            gtk::FileDialog::builder()
                .title("Choose a folder for code review")
                .build()
                .select_folder(
                    Some(&self.ui.window),
                    None::<&gio::Cancellable>,
                    move |result| {
                        if let Ok(file) = result
                            && let Some(path) = file
                                .path()
                                .and_then(|p| p.into_os_string().into_string().ok())
                        {
                            emit(&tx, Event::CodeReview(Action::Folder(epoch, path, seed)));
                        }
                    },
                );
            return;
        }
        dialog::show(self, seed);
    }
    pub fn code_review_action(&mut self, action: Action) {
        if !self.review_available() {
            return;
        }
        match action {
            Action::Open => self.code_review_open(None),
            Action::Folder(epoch, path, seed) => {
                if self.tasks.navigation == epoch
                    && self.active.path.is_empty()
                    && self.active.id.is_none()
                {
                    self.event(Event::Folder(path.into()));
                    self.code_review_open(seed);
                }
            }
            Action::Start {
                epoch,
                path,
                target,
                command,
            } => {
                if self.tasks.navigation != epoch
                    || self.active.path != path
                    || !self.ensure_project()
                {
                    return;
                }
                self.active.staged.clear();
                self.active.code_review = Some(Job::new(target, command));
                self.begin_turn();
            }
        }
    }
    pub fn review_configured(&mut self, result: &Value) {
        if self.blocked()
            || self.active.goal.active()
            || !self.active.attached
            || !result.is_object()
        {
            self.finish();
            self.ui.message(
                if self.blocked() {
                    self.budget_notice()
                } else {
                    "Chat settings changed. Reopen code review."
                },
                true,
            );
            return;
        }
        if let (Some(job), Some(thread)) = (&self.active.code_review, &self.active.id) {
            self.active.plan_sent = false;
            self.ui.message("Starting code review…", false);
            self.request(
                Request::StartReview,
                "review/start",
                job.target.request(thread),
            );
        }
    }
    pub fn review_started(&mut self, r: &Value) {
        let id = string(&r["turn"]["id"]);
        if id.is_empty() || r["reviewThreadId"].as_str() != self.active.id.as_deref() {
            self.finish();
            self.ui.message(
                "The server did not confirm the requested review. Check chat history.",
                true,
            );
            return;
        }
        self.running(id);
    }
    pub fn review_running(&mut self) {
        let Some(job) = self.active.code_review.as_mut() else {
            return;
        };
        if let Some(command) = job.command.take()
            && command == ui::content(&self.ui.prompt)
        {
            self.ui.prompt.buffer().set_text("");
        }
        self.ui.message("Reviewing code…", false);
        self.ui.bottom();
        self.enforce();
    }
    pub fn review_child(&mut self, turn: &Value) {
        // Item events and completion belong to the root. The interrupt API
        // addresses the live child whose ID arrives in turn/started.
        let child = string(&turn["id"]);
        if self.active.turn.is_some()
            && !child.is_empty()
            && turn["rootTurnId"].as_str() == self.active.turn.as_deref()
            && let Some(job) = &mut self.active.code_review
            && job.child.as_deref() != Some(child)
        {
            job.child = Some(child.to_owned());
            if job.stop_requested {
                self.active.phase = Phase::Running;
                self.interrupt();
            }
        }
    }
}

// With itemsView=full, a review is saved as two turns. The root
// includes both an exit summary and a regular assistant message. Its
// interrupted child repeats the instructions as a synthetic user prompt.
// The older child can be on the next page. Match by ID, never by text.
pub fn restore(roots: &mut std::collections::HashSet<String>, turns: &mut [Value]) {
    for turn in turns.iter_mut() {
        let id = string(&turn["id"]).to_owned();
        if id.is_empty() {
            continue;
        }
        let Some(items) = turn["items"].as_array_mut() else {
            continue;
        };
        if items.iter().any(|i| i["type"] == "enteredReviewMode") {
            roots.insert(id);
        }
        if items.iter().any(|i| {
            i["type"] == "agentMessage"
                && i["phase"] != "commentary"
                && !string(&i["text"]).is_empty()
        }) {
            items.retain(|i| i["type"] != "exitedReviewMode");
        }
    }
    for turn in turns {
        let root = string(&turn["rootTurnId"]);
        if turn["status"] == "interrupted"
            && string(&turn["id"]) != root
            && roots.contains(root)
            && let Some(items) = turn["items"].as_array_mut()
        {
            items.retain(|i| i["type"] != "userMessage" || !i["clientId"].is_null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_review_history_renders_once_across_page_boundaries() {
        let mut roots = Default::default();
        let mut page = [json!({"id":"root","items":[
            {"type":"enteredReviewMode","review":"check naming"},
            {"type":"exitedReviewMode","review":"Looks good"},
            {"type":"agentMessage","text":"Looks good"}]})];
        restore(&mut roots, &mut page);
        assert_eq!(crate::items(&page[0]["items"]).len(), 2);
        let mut older = [
            json!({"id":"child","rootTurnId":"root","status":"interrupted","items":[{"type":"userMessage"},{"type":"commandExecution"}]}),
            json!({"id":"other","rootTurnId":"unrelated","status":"interrupted","items":[{"type":"userMessage"}]}),
            json!({"id":"root","rootTurnId":"root","status":"interrupted","items":[{"type":"userMessage"}]}),
            json!({"id":"later","rootTurnId":"root","status":"completed","items":[{"type":"userMessage"}]}),
        ];
        restore(&mut roots, &mut older);
        assert_eq!(older[0]["items"], json!([{"type":"commandExecution"}]));
        for t in &older[1..] {
            assert_eq!(t["items"][0]["type"], "userMessage");
        }
    }
    #[test]
    fn inline_targets_never_include_composer_input() {
        for (target, value) in [
            (Target::Changes, json!({"type":"uncommittedChanges"})),
            (
                Target::Base("main".into()),
                json!({"type":"baseBranch","branch":"main"}),
            ),
            (
                Target::Commit("abc".into()),
                json!({"type":"commit","sha":"abc"}),
            ),
            (
                Target::Custom("check callers".into()),
                json!({"type":"custom","instructions":"check callers"}),
            ),
        ] {
            assert_eq!(
                target.request("t"),
                json!({"threadId":"t","delivery":"inline","target":value})
            );
        }
    }
    #[test]
    fn review_output_is_delivered_once_including_an_interruption() {
        let mut job = Job::new(Target::Changes, None);
        let exit = json!({"type":"exitedReviewMode","review":"No reply"});
        let msg = json!({"type":"agentMessage","text":"Review was interrupted."});
        assert!(job.defer(&exit));
        assert!(!job.defer(&msg));
        assert_eq!(job.fallback(&json!({"items":[msg]})), None);
        let mut job = Job::new(Target::Changes, None);
        job.defer(&exit);
        assert_eq!(job.fallback(&json!({})), Some(exit));
        assert_eq!(job.fallback(&json!({})), None);
    }
}
