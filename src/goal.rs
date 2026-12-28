//! Persistent goals belong to the Codex thread. A successful activation
//! starts its own turns. Never echo the objective as a second user prompt.
mod dialog;
use crate::{Alert, Client, Event, Phase, Request, Sender, emit, transcript::string, ui};
use gtk::prelude::*;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Active,
    Paused,
    Blocked,
    Usage,
    Budget,
    Complete,
}
impl Status {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "active" => Self::Active,
            "paused" => Self::Paused,
            "blocked" => Self::Blocked,
            "usageLimited" => Self::Usage,
            "budgetLimited" => Self::Budget,
            "complete" => Self::Complete,
            _ => return None,
        })
    }
    fn label(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Paused => "PAUSED",
            Self::Blocked => "BLOCKED",
            Self::Usage => "USAGE LIMIT",
            Self::Budget => "TOKEN LIMIT",
            Self::Complete => "COMPLETE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Goal {
    objective: String,
    status: Status,
    budget: Option<u64>,
    used: u64,
    seconds: u64,
    created: i64,
}

impl Goal {
    fn parse(id: &str, v: &Value) -> Option<Self> {
        let objective = v["objective"].as_str()?;
        if id.is_empty()
            || v["threadId"] != id
            || objective.trim().is_empty()
            || objective.contains('\0')
        {
            return None;
        }
        let budget = if v["tokenBudget"].is_null() {
            None
        } else {
            Some(v["tokenBudget"].as_u64()?)
        };
        Some(Self {
            objective: objective.into(),
            status: Status::parse(string(&v["status"]))?,
            budget,
            used: v["tokensUsed"].as_u64()?,
            seconds: v["timeUsedSeconds"].as_u64()?,
            created: v["createdAt"].as_i64()?,
        })
    }
    fn same_settings(&self, other: &Self) -> bool {
        self.status == other.status
            && self.budget == other.budget
            && self.objective == other.objective
            && self.created == other.created
    }
    fn stats(&self) -> String {
        let tokens = crate::status::number(self.used);
        let budget = self
            .budget
            .map(|n| format!(" / {}", crate::status::number(n)))
            .unwrap_or_default();
        let minutes = self.seconds / 60;
        let time = if minutes >= 60 {
            format!("{}h {:02}m", minutes / 60, minutes % 60)
        } else {
            format!("{}m {:02}s", minutes, self.seconds % 60)
        };
        format!("{tokens}{budget} tokens   ·   {time}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Save {
        objective: String,
        budget: Option<u64>,
        start: bool,
    },
    Continue,
    Pause,
    Limit,
    Clear,
}
impl Intent {
    fn starts(&self) -> bool {
        matches!(self, Self::Save { start: true, .. } | Self::Continue)
    }
    fn rpc(&self, id: &str) -> (&'static str, Value) {
        let mut v = json!({"threadId":id,"origin":"user"});
        match self {
            Self::Clear => return ("thread/goal/clear", v),
            Self::Pause => v["status"] = json!("paused"),
            Self::Limit => {
                v["status"] = json!("paused");
                v["origin"] = json!("automatic");
            }
            Self::Continue => v["status"] = json!("active"),
            Self::Save {
                objective,
                budget,
                start,
            } => {
                v["objective"] = json!(objective);
                v["tokenBudget"] = json!(budget);
                v["status"] = json!(if *start { "active" } else { "paused" });
            }
        }
        ("thread/goal/set", v)
    }
}
pub enum Action {
    Open,
    Apply(u64, Intent),
}
pub enum Op {
    Read(u64),
    Configure,
    Disarm,
    Write(Intent),
}

#[derive(Default)]
pub struct State {
    current: Option<Goal>,
    revision: u64,
    // Loading an active goal from history is observational. Only a locally
    // activated goal or a local turn can own subsequent automatic turns.
    pub owned: bool,
    pub preparing: Option<Intent>,
    pending: bool,
    pub outcome: Option<Alert>,
    reading: bool,
    failure: Option<String>,
    editor: Option<dialog::Editor>,
    draft: Option<String>,
    open_after_read: Option<String>,
}
impl State {
    pub fn active(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|g| g.status == Status::Active)
    }
    pub fn running(&self) -> bool {
        self.active() && self.owned
    }
    pub fn retain(&self) -> bool {
        self.running() || self.pending || self.preparing.is_some()
    }
    pub fn busy(&self) -> bool {
        self.pending || self.preparing.is_some()
    }
    pub fn checking(&self) -> bool {
        self.reading
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn title(&self) -> Option<&str> {
        match &self.preparing {
            Some(Intent::Save { objective, .. }) => Some(objective),
            _ => self.current.as_ref().map(|g| g.objective.as_str()),
        }
    }
    fn record(&mut self, new: Option<Goal>) {
        let same = match (&self.current, &new) {
            (Some(a), Some(b)) => a.same_settings(b),
            (None, None) => true,
            _ => false,
        };
        self.current = new;
        self.failure = None;
        self.revision = self.revision.wrapping_add(1);
        if !self.active() {
            self.owned = false;
        }
        if let Some(editor) = self.editor.as_ref().filter(|e| e.window.is_visible()) {
            if same {
                if let Some(g) = &self.current {
                    editor.stats.set_text(&g.stats());
                }
            } else {
                editor.stale();
            }
        }
    }
}

fn input(objective: &str, limit: &str, used: u64, start: bool) -> Result<Intent, &'static str> {
    let s = objective.trim();
    if s.is_empty() || s.contains('\0') {
        return Err("Enter a goal first.");
    }
    if s.chars().count() > 4000 {
        return Err("Use at most 4,000 characters for the goal.");
    }
    let budget = match limit.trim() {
        "" => None,
        n => Some(
            n.parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("Use a positive whole number or leave the budget blank.")?
                as u64,
        ),
    };
    if start && budget.is_some_and(|n| n <= used) {
        return Err("Raise the token budget above the amount already used.");
    }
    Ok(Intent::Save {
        objective: s.to_owned(),
        budget,
        start,
    })
}

pub struct Summary {
    pub button: gtk::Button,
    objective: gtk::Label,
    heading: gtk::Label,
    stats: gtk::Label,
}
impl Summary {
    pub fn new(tx: &Sender) -> Self {
        let button = gtk::Button::new();
        button.add_css_class("goal-card");
        button.set_visible(false);
        button.set_tooltip_text(Some("Manage the goal  ·  Ctrl+Shift+G"));
        let tx = tx.clone();
        button.connect_clicked(move |_| emit(&tx, Event::Goal(Action::Open)));
        let col = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&crate::icons::icon("goal"));
        let heading = ui::label("GOAL", "section");
        row.append(&heading);
        let stats = ui::short("");
        stats.add_css_class("minor");
        stats.set_xalign(1.);
        row.append(&stats);
        row.append(&crate::icons::icon("go-next-symbolic"));
        col.append(&row);
        let objective = ui::short("");
        objective.set_wrap(true);
        objective.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        objective.set_lines(3);
        col.append(&objective);
        button.set_child(Some(&col));
        Self {
            button,
            objective,
            heading,
            stats,
        }
    }
}
impl Client {
    pub fn goal_sync(&self) {
        let s = &self.active.goal;
        let b = &self.ui.goal;
        b.set_visible(!self.web.active);
        b.set_sensitive(
            self.ready && !s.busy() && matches!(self.active.phase, Phase::Idle | Phase::Running),
        );
        let class = match s.current.as_ref().map(|g| g.status) {
            Some(Status::Active) if s.owned => "goal-live",
            Some(Status::Complete) => "goal-done",
            Some(_) => "goal-held",
            None => "",
        };
        for name in ["goal-live", "goal-done", "goal-held"] {
            if name == class {
                b.add_css_class(name);
            } else {
                b.remove_css_class(name);
            }
        }
        let tip = if let Some(g) = &s.current {
            format!(
                "Goal · {} · {}\n{}\nCtrl+Shift+G",
                g.status.label(),
                g.stats(),
                g.objective.chars().take(180).collect::<String>()
            )
        } else {
            "Persistent goal  ·  Ctrl+Shift+G".into()
        };
        b.set_tooltip_text(Some(&tip));
        let caption = match &s.current {
            Some(g) if g.status == Status::Active && !s.owned => "SAVED",
            Some(g) => g.status.label(),
            _ => "",
        };
        let card = &self.ui.goal_summary;
        if let Some(g) = &s.current {
            card.heading.set_text(&format!("GOAL   /   {caption}"));
            card.stats.set_text(&g.stats());
            card.objective.set_text(&g.objective);
        }
        card.button
            .set_visible(!self.web.active && s.current.is_some());
        card.button.set_sensitive(b.is_sensitive());
        self.ui.goal_label.set_text(caption);
        self.ui
            .goal_label
            .set_visible(s.current.is_some() && self.ui.window.width() >= 950);
    }
    pub fn goal_read(&mut self) {
        if let Some(id) = &self.active.id
            && !self.active.goal.reading
            && !self.active.goal.busy()
        {
            self.active.goal.reading = true;
            self.request(
                Request::Goal(Op::Read(self.active.goal.revision)),
                "thread/goal/get",
                json!({"threadId":id}),
            );
        }
    }
    pub fn goal_open(&mut self, seed: String) {
        if !self.foreground
            || self.web.active
            || !self.ready
            || self.active.goal.busy()
            || self.branching_current()
        {
            return;
        }
        if self.active.id.is_some() && !self.active.goal.running() {
            self.active.goal.open_after_read = Some(seed);
            self.goal_read();
        } else {
            self.goal_show(seed);
        }
    }
    fn goal_show(&mut self, seed: String) {
        if !self.foreground || !self.ready || self.web.active {
            return;
        }
        if let Some(err) = &self.active.goal.failure {
            self.ui.message(err, true);
            return;
        }
        let seed = if seed.is_empty() {
            self.active.goal.draft.as_deref().unwrap_or("")
        } else {
            &seed
        };
        let dialog = dialog::show(self, seed);
        self.active.goal.editor = Some(dialog);
    }
    pub fn goal_action(&mut self, action: Action) {
        let Action::Apply(epoch, intent) = action else {
            return self.goal_open(String::new());
        };
        if !self.foreground
            || self.web.active
            || !self.ready
            || self.tasks.navigation != epoch
            || self.active.goal.busy()
            || !self
                .active
                .goal
                .editor
                .as_ref()
                .is_some_and(|e| e.window.is_visible() && e.actions.is_sensitive())
        {
            return;
        }
        if let Intent::Save { objective, .. } = &intent {
            self.active.goal.draft = Some(objective.clone());
        }
        self.active.goal.editor.take();
        if intent == Intent::Pause && self.active.goal.active() {
            self.write_goal(Intent::Pause);
            self.active.flow.pause();
            if !self.active.incoming {
                self.interrupt();
            }
            return;
        }
        if self.active.phase != Phase::Idle
            || self.branching_current()
            || self.active.goal.running()
        {
            self.ui
                .message("Wait until this turn ends to edit the goal.", true);
            return;
        }
        if intent.starts() && self.blocked() {
            self.ui.message(self.budget_notice(), true);
            return;
        }
        if intent.starts() && (self.ui.plan.is_active() || self.active.proposal.is_some()) {
            self.ui.message(
                "Switch to Default and finish the attached plan before starting a goal.",
                true,
            );
            return;
        }
        if self.active.id.is_none() && self.active.proposal.is_some() {
            self.ui.message(
                "Send or remove the attached plan before saving a goal.",
                true,
            );
            return;
        }
        if intent.starts() || self.active.id.is_none() {
            if !self.ensure_project() {
                return;
            }
            self.active.staged.clear();
            self.active.goal.preparing = Some(intent);
            // The server can begin work immediately during thread/resume.
            // Put a saved active goal on hold before applying local settings.
            if self.active.goal.active() {
                self.active.phase = Phase::Starting;
                let id = self.active.id.as_deref().unwrap();
                let (method, args) = Intent::Pause.rpc(id);
                self.request(Request::Goal(Op::Disarm), method, args);
            } else {
                self.begin_turn();
            }
        } else {
            self.write_goal(intent);
        }
    }
    pub fn goal_prepare(&mut self) {
        if !self
            .active
            .goal
            .preparing
            .as_ref()
            .is_some_and(Intent::starts)
        {
            if let Some(intent) = self.active.goal.preparing.take() {
                self.write_goal(intent);
            }
            return;
        }
        if self.blocked() {
            self.goal_failed(self.budget_notice());
            return;
        }
        self.request(
            Request::Goal(Op::Configure),
            "thread/settings/update",
            self.default_settings(),
        );
    }
    // Both persistent goals and inline reviews run without a turn/start
    // request. Apply the same model, reasoning level and reviewer first.
    pub fn default_settings(&self) -> Value {
        let mut settings = json!({"threadId":self.active.id,"approvalPolicy":"on-request","approvalsReviewer":self.ui.reviewer().wire()});
        let model = self
            .model()
            .and_then(|m| m["model"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.active.active_model);
        let effort = self
            .active
            .efforts
            .get((self.ui.effort.selected() as usize).wrapping_sub(1))
            .map(String::as_str);
        if !model.is_empty() {
            settings["model"] = json!(model);
            crate::commands::plan_params(&mut settings, model, effort, false);
        }
        if let Some(e) = effort {
            settings["effort"] = json!(e);
        }
        settings
    }
    fn write_goal(&mut self, intent: Intent) {
        let Some(id) = self.active.id.as_deref() else {
            return;
        };
        let (method, args) = intent.rpc(id);
        self.active.goal.pending = true;
        self.request(Request::Goal(Op::Write(intent)), method, args);
    }
    pub fn pause_goal(&mut self, automatic: bool) {
        if self.active.goal.running() && !self.active.goal.busy() {
            self.write_goal(if automatic {
                Intent::Limit
            } else {
                Intent::Pause
            });
        }
    }
    fn goal_failed(&mut self, message: &str) {
        self.active.goal.preparing = None;
        self.active.goal.pending = false;
        if self.active.phase == Phase::Starting {
            self.finish();
        }
        self.ui.message(message, true);
    }
    pub fn goal_reply(&mut self, op: Op, v: &Value) {
        let r = &v["result"];
        let failure = if !v["error"].is_null() {
            Some(
                v["error"]["message"]
                    .as_str()
                    .filter(|s| !s.contains('\0'))
                    .unwrap_or("Goal request failed"),
            )
        } else {
            None
        };
        let id = self.active.id.as_deref().unwrap_or("");
        let goal = Goal::parse(id, &r["goal"]);
        if let Op::Read(seq) = op {
            let s = &mut self.active.goal;
            s.reading = false;
            if s.revision == seq && !s.busy() {
                if let Some(msg) = failure {
                    s.failure = Some(format!("Could not read the goal · {msg}"));
                } else if r.is_object() && (r["goal"].is_null() || goal.is_some()) {
                    s.record(goal);
                } else {
                    s.failure = Some("The server returned an invalid goal.".into());
                }
            }
            if let Some(seed) = s.open_after_read.take() {
                self.goal_show(seed);
            }
            return;
        }
        if let Some(msg) = failure {
            self.goal_failed(&format!("Goal update failed · {msg}"));
            self.goal_read();
            return;
        }
        match op {
            Op::Read(_) => unreachable!(),
            Op::Disarm => {
                if !goal.as_ref().is_some_and(|g| g.status == Status::Paused) {
                    return self
                        .goal_failed("Could not confirm a paused goal. No chat was resumed.");
                }
                self.active.goal.record(goal);
                self.begin_turn();
            }
            Op::Configure => {
                if self.blocked() {
                    return self.goal_failed(self.budget_notice());
                }
                if let Some(intent) = self.active.goal.preparing.take() {
                    self.active.plan_sent = false;
                    self.write_goal(intent);
                }
            }
            Op::Write(intent) => {
                self.active.goal.pending = false;
                if intent == Intent::Clear {
                    if !r["cleared"].is_boolean() {
                        return self.goal_failed("Could not confirm that the goal was cleared.");
                    }
                } else if goal.is_none() {
                    return self
                        .goal_failed("Could not verify the updated goal. Reopen the goal panel.");
                }
                self.active.goal.record(goal);
                if intent == Intent::Pause
                    && self.active.phase == Phase::Running
                    && !self.active.incoming
                {
                    self.interrupt();
                }
                if intent.starts() && self.active.goal.active() {
                    self.active.goal.owned = true;
                }
                if self.active.phase == Phase::Starting {
                    self.active.phase = Phase::Idle;
                    self.ui.show_chat(true);
                }
                if matches!(intent, Intent::Save { .. } | Intent::Clear) {
                    self.active.goal.draft = None;
                    if matches!(
                        crate::commands::parse(&ui::content(&self.ui.prompt)),
                        Some(crate::commands::Command::Goal(_))
                    ) {
                        self.ui.prompt.buffer().set_text("");
                    }
                }
                let message = match intent {
                    Intent::Clear => "Goal cleared",
                    Intent::Limit => self.budget_notice(),
                    _ if self.active.goal.running() => "Goal active · waiting for Codex…",
                    _ => "Goal saved",
                };
                if self.active.phase == Phase::Idle {
                    self.ui.message(message, false);
                    if self.foreground {
                        self.ui.prompt.grab_focus();
                    }
                }
                self.list(false);
                self.enforce();
            }
        }
    }
    pub fn goal_changed(&mut self, p: &Value, cleared: bool) {
        let prior = self.active.goal.running();
        let data = if cleared {
            None
        } else {
            let Some(g) = Goal::parse(string(&p["threadId"]), &p["goal"]) else {
                return;
            };
            Some(g)
        };
        self.active.goal.record(data);
        if self.active.goal.active()
            && self.active.phase == Phase::Running
            && !self.active.incoming
            && self.active.attached
        {
            self.active.goal.owned = true;
        }
        if prior && let Some(g) = &self.active.goal.current {
            let outcome = match g.status {
                Status::Budget | Status::Usage => Some(Alert::GoalLimit),
                Status::Blocked => Some(Alert::GoalBlocked),
                Status::Complete => Some(Alert::GoalDone),
                _ => None,
            };
            if self.active.turn.is_some() {
                self.active.goal.outcome = outcome;
            } else if let Some(a) = outcome {
                a.send(self);
            }
        }
        self.enforce();
        self.sync();
    }
    pub fn goal_turn(&mut self, id: &str) {
        self.active.phase = Phase::Running;
        self.active.turn = Some(id.into());
        self.active.incoming = false;
        self.ui.show_chat(true);
        self.active.log.bind_thread(&self.active.id);
        self.active
            .log
            .context(Some(&self.active.path), &self.active.tx);
        self.active.log.turn(id);
        self.ui.progress.begin();
        if self.ui.browser.is_active() {
            self.active.browser.begin("", vec![]);
        }
        self.ui.message("Working on goal…", false);
        self.enforce();
    }
    pub fn goal_intermediate(&self, p: &Value) -> bool {
        self.active.goal.running()
            && p["turn"]["status"] == "completed"
            && p["turn"]["error"].is_null()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(status: &str) -> Value {
        json!({"threadId":"one","objective":"Review the patch","status":status,
            "tokenBudget":3000,"tokensUsed":1278,"timeUsedSeconds":3799,"createdAt":1})
    }

    #[test]
    fn opening_history_cannot_adopt_an_active_goal() {
        let mut s = State::default();
        s.record(Goal::parse("one", &sample("active")));
        assert!(s.active());
        assert!(!s.running());
        assert!(!s.retain());
        assert_eq!(s.title(), Some("Review the patch"));
        s.owned = true;
        assert!(s.running() && s.retain());
        s.record(Goal::parse("one", &sample("paused")));
        assert!(!s.running() && !s.owned);
        s.record(Goal::parse("one", &sample("active")));
        assert!(!s.running());
        s.reset();
        assert!(s.current.is_none());
    }

    #[test]
    fn another_thread_and_malformed_replies_do_not_change_goal_state() {
        assert!(Goal::parse("two", &sample("active")).is_none());
        for v in [
            Value::Null,
            sample("unknown"),
            json!({"threadId":"one","status":"active","objective":"text"}),
        ] {
            assert!(Goal::parse("one", &v).is_none());
        }
        let mut v = sample("complete");
        assert_eq!(
            Goal::parse("one", &v).unwrap().stats(),
            "1,278 / 3,000 tokens   ·   1h 03m"
        );
        v["objective"] = json!("bad\u{0}text");
        assert!(Goal::parse("one", &v).is_none());
    }

    #[test]
    fn progress_updates_do_not_disable_open_controls() {
        let mut v = sample("active");
        let g = Goal::parse("one", &v).unwrap();
        v["tokensUsed"] = json!(2500);
        v["timeUsedSeconds"] = json!(7701);
        assert!(g.same_settings(&Goal::parse("one", &v).unwrap()));
        for status in [
            "paused",
            "blocked",
            "budgetLimited",
            "usageLimited",
            "complete",
        ] {
            assert!(!g.same_settings(&Goal::parse("one", &sample(status)).unwrap()));
        }
        v["objective"] = json!("New task");
        assert!(!g.same_settings(&Goal::parse("one", &v).unwrap()));
    }

    #[test]
    fn objective_and_budget_follow_server_rules() {
        assert!(input("  ", "", 0, false).is_err());
        assert!(input(&"🗺".repeat(4000), "", 0, true).is_ok());
        assert!(input(&"🗺".repeat(4001), "", 0, true).is_err());
        for cap in ["0", "-3", "1.5", "123,000", "99999999999999999999"] {
            assert!(input("a", cap, 0, false).is_err());
        }
        assert!(input("draft", "500", 500, true).is_err());
        assert!(input("draft", "500", 500, false).is_ok());
        assert!(input("draft", "501", 500, true).is_ok());
    }

    #[test]
    fn an_automatic_limit_can_only_pause_and_never_grants_resume() {
        let (m, p) = Intent::Limit.rpc("one");
        assert_eq!(m, "thread/goal/set");
        assert_eq!(
            p,
            json!({"threadId":"one","origin":"automatic","status":"paused"})
        );
        assert_eq!(Intent::Pause.rpc("one").1["origin"], "user");
        assert_eq!(
            Intent::Continue.rpc("one").1,
            json!({"threadId":"one","origin":"user","status":"active"})
        );
        assert_eq!(
            Intent::Clear.rpc("one"),
            (
                "thread/goal/clear",
                json!({"threadId":"one","origin":"user"})
            )
        );
        let (_, v) = input("  Try it  ", " ", 55, true).unwrap().rpc("one");
        assert_eq!(
            v,
            json!({"threadId":"one","origin":"user","status":"active","objective":"Try it","tokenBudget":null})
        );
    }
}
