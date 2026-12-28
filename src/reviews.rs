// Approvals are scoped to the currently open thread. An expired request gets
// a negative response exactly once. A later decision asks for a fresh attempt.
use crate::{Event, Sender, browser, emit, press, ui};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(30);
mod history;
mod panel;
pub use history::Decisions;

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Allow,
    Decline,
    Defer,
    Expire,
    Toggle,
    Next,
}

pub struct Review {
    pub id: Value,
    pub key: Value,
    pub title: &'static str,
    pub detail: String,
    pub yes: Value,
    pub no: Value,
    pub call: Option<browser::Call>,
    pub reference: String,
    pub late: bool,
    serial: u64,
    created: Instant,
}
impl Review {
    pub fn new(
        id: &Value,
        key: Value,
        title: &'static str,
        detail: String,
        yes: Value,
        no: Value,
    ) -> Self {
        Self {
            id: id.clone(),
            key,
            title,
            detail,
            yes,
            no,
            call: None,
            reference: String::new(),
            late: false,
            serial: 0,
            created: Instant::now(),
        }
    }
    pub fn notice(&self) -> String {
        let params = &self.key["params"];
        let subject = if let Some(call) = &self.call {
            let ref_id = call.args["ref"]
                .as_str()
                .map(|n| format!(" on control {n}"))
                .unwrap_or_default();
            format!("browser action {}{ref_id}", call.args["action"])
        } else if let Some(cmd) = params["command"]
            .as_str()
            .filter(|s| s.len() <= 150 && !s.chars().any(char::is_control))
        {
            format!("command {} in {}", json!(cmd), params["cwd"])
        } else if let Some(host) = params["networkApprovalContext"]["host"].as_str() {
            format!("network request to {}", json!(host))
        } else {
            format!("request {}", json!(self.reference))
        };
        let note = if self.fresh_required() {
            " Ask again at the human checkpoint."
        } else {
            ""
        };
        format!(
            "I approved a single retry of the deferred {subject}. If still needed, retry unchanged with normal permission checks and continue.{note}"
        )
    }
    fn fresh_required(&self) -> bool {
        matches!(
            self.key["params"]["kind"].as_str(),
            Some("humanCommand" | "writeStdin")
        )
    }
}

// Drop callback identifiers only. In particular keep cwd, environment, actual
// patch, network target and all permission fields when matching a single retry.
pub fn key(method: &str, params: &Value, patch: Option<&Value>) -> Value {
    let mut args = params.clone();
    if let Some(fields) = args.as_object_mut() {
        for name in ["turnId", "itemId", "approvalId", "startedAtMs", "reason"] {
            fields.remove(name);
        }
    }
    json!({"method":method,"params":args,"patch":patch})
}

pub fn patch_summary(changes: &Value) -> Option<String> {
    let files = changes.as_array()?;
    if files.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for file in files {
        let path = file["path"].as_str().filter(|s| !s.trim().is_empty())?;
        let op = file["kind"]["type"].as_str()?;
        let target = file["kind"]["move_path"]
            .as_str()
            .map(|to| format!(" → {}", json!(to)))
            .unwrap_or_default();
        parts.push(format!(
            "{op}  {}{target}\n{}",
            json!(path),
            file["diff"].as_str()?
        ));
    }
    Some(parts.join("\n\n"))
}

#[derive(Default)]
pub struct Queue {
    entries: Vec<Review>,
    next: u64,
    expanded: bool,
    grants: Vec<Value>,
}
impl Queue {
    pub(crate) fn phone_review(&self) -> Option<Value> {
        let r = self.entries.first()?;
        Some(json!({"ref":r.serial.to_string(),"title":r.title,"detail":r.detail,"late":r.late}))
    }
    pub fn counts(&self) -> (usize, usize) {
        let late = self.entries.iter().filter(|r| r.late).count();
        (self.entries.len() - late, late)
    }
    pub fn take_pending(&mut self) -> Vec<Review> {
        self.grants.clear();
        self.entries.extract_if(.., |r| !r.late).collect()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.expanded = false;
        self.grants.clear();
    }
    pub fn finish(&mut self) {
        self.entries.retain(|r| r.late);
        self.grants.clear();
    }
    pub fn grant(&mut self, r: &Review) {
        if !r.fresh_required() {
            self.grants.push(r.key.clone());
        }
    }
    pub fn consume(&mut self, r: &Review) -> bool {
        if let Some(i) = self.grants.iter().position(|k| k == &r.key) {
            self.grants.remove(i);
            return true;
        }
        false
    }
    pub fn has_browser(&self) -> bool {
        self.entries.iter().any(|r| !r.late && r.call.is_some())
    }
    pub fn deferred(&self, r: &Review) -> bool {
        self.entries.iter().any(|old| old.late && old.key == r.key)
    }
    pub fn resolve(&mut self, id: &Value) {
        self.entries.retain(|r| r.late || r.id != *id);
    }
    pub fn push(&mut self, mut review: Review, tx: &Sender) {
        self.next += 1;
        let serial = self.next;
        review.serial = serial;
        if !review.late {
            let tx = tx.clone();
            glib::timeout_add_local_once(WINDOW, move || {
                emit(&tx, Event::Review(serial, Action::Expire))
            });
        } else {
            self.expanded = false;
        }
        self.entries.push(review);
    }
    pub fn act(&mut self, serial: u64, action: Action) -> Option<Review> {
        let index = self.entries.iter().position(|r| r.serial == serial)?;
        let r = &self.entries[index];
        if matches!(action, Action::Expire | Action::Defer) && r.late {
            return None;
        }
        if action == Action::Next && r.late {
            self.entries.rotate_left(1);
            return None;
        }
        if action == Action::Toggle {
            self.expanded = !self.expanded;
            return None;
        }
        self.expanded = false;
        Some(self.entries.remove(index))
    }
    pub fn render(&self, container: &gtk::Box, tx: &Sender) {
        while let Some(w) = container.first_child() {
            container.remove(&w);
        }
        let Some(r) = self
            .entries
            .iter()
            .find(|r| !r.late)
            .or_else(|| self.entries.first())
        else {
            container.set_visible(false);
            return;
        };
        container.set_visible(true);
        let button = |name: &str, action: Action, style: press::Style| {
            let b = gtk::Button::new();
            press::key(&b, &ui::label(name, "action"), style);
            let tx = tx.clone();
            let serial = r.serial;
            b.connect_clicked(move |_| emit(&tx, Event::Review(serial, action)));
            b
        };
        let count = self.entries.len();
        let all = gtk::Button::with_label("All  ·  F7");
        all.set_tooltip_text(Some("Review approvals in this chat"));
        let sender = tx.clone();
        all.connect_clicked(move |_| emit(&sender, Event::Approvals));
        if r.late && !self.expanded {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let msg = if count == 1 {
                format!("Deferred  ·  {}", r.title)
            } else {
                format!("{count} deferred approvals")
            };
            row.append(&ui::short(&msg));
            row.append(&all);
            row.append(&button("REVIEW", Action::Toggle, press::Style::Key));
            container.append(&row);
            return;
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let heading = ui::short(r.title);
        heading.add_css_class("title");
        row.append(&heading);
        if count > 1 {
            row.append(&ui::label(&format!("+{}", count - 1), "minor"));
        }
        let clock = ui::label("", "minor");
        row.append(&clock);
        row.append(&all);
        if r.late {
            clock.set_text("Skipped earlier · approval requests a retry");
        } else {
            let start = r.created;
            let tick = move || {
                let left = WINDOW.saturating_sub(start.elapsed()).as_secs_f32().ceil() as u32;
                format!("Skip and continue in {left}s")
            };
            clock.set_text(&tick());
            let weak = clock.downgrade();
            glib::timeout_add_local(Duration::from_millis(250), move || {
                let Some(label) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                label.set_text(&tick());
                glib::ControlFlow::Continue
            });
        }
        container.append(&row);
        let detail = ui::label(&r.detail, "review-detail");
        detail.set_wrap(true);
        detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        detail.set_selectable(true);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&detail)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(30)
            .max_content_height(110)
            .propagate_natural_height(true)
            .build();
        container.append(&scroll);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_halign(gtk::Align::End);
        if r.late && count > 1 {
            actions.append(&button("NEXT", Action::Next, press::Style::Key));
        }
        actions.append(&button(
            if r.late { "HIDE" } else { "LATER" },
            if r.late {
                Action::Toggle
            } else {
                Action::Defer
            },
            press::Style::Key,
        ));
        actions.append(&button(
            if r.late { "DISMISS" } else { "DECLINE" },
            Action::Decline,
            press::Style::Key,
        ));
        let confirm = if r.late {
            "APPROVE RETRY"
        } else if r.yes["scope"] == "turn" {
            "ALLOW FOR TURN"
        } else {
            "ALLOW ONCE"
        };
        actions.append(&button(confirm, Action::Allow, press::Style::Danger));
        container.append(&actions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cmd(kind: &str) -> Review {
        let params = json!({"kind":kind,"threadId":"t","command":"cargo test","cwd":"/src","itemId":"aaa","reason":"test"});
        Review::new(
            &json!(1),
            key("command", &params, None),
            "Command",
            String::new(),
            json!(true),
            json!(false),
        )
    }
    #[test]
    fn exact_retry_only_once() {
        let mut q = Queue::default();
        let r = cmd("command");
        q.grant(&r);
        for field in [
            "cwd",
            "environmentId",
            "threadId",
            "command",
            "networkApprovalContext",
        ] {
            let mut other = cmd("command");
            other.key["params"][field] = json!("changed");
            assert!(!q.consume(&other));
        }
        assert!(q.consume(&r));
        assert!(!q.consume(&r));
        let human = cmd("humanCommand");
        q.grant(&human);
        assert!(!q.consume(&human));
        q.grant(&r);
        q.finish();
        assert!(!q.consume(&r));
    }
    #[test]
    fn callback_changes_but_patch_must_match() {
        let p = json!({"itemId":"1","threadId":"t","turnId":"x","grantRoot":"/src"});
        let mut n = p.clone();
        n["itemId"] = json!("2");
        n["turnId"] = json!("y");
        let a = key("patch", &p, Some(&"old".into()));
        assert_eq!(a, key("patch", &n, Some(&"old".into())));
        assert_ne!(a, key("patch", &n, Some(&"new".into())));
        let add = json!([{"path":"alpha","kind":{"type":"add"},"diff":"data"}]);
        let moved =
            json!([{"path":"alpha","kind":{"type":"update","move_path":"beta"},"diff":"data"}]);
        assert_ne!(key("patch", &p, Some(&add)), key("patch", &n, Some(&moved)));
        assert!(patch_summary(&moved).unwrap().contains("beta"));
        assert!(patch_summary(&json!([])).is_none());
    }
    #[test]
    fn late_decision_survives_resolution_and_ignores_expired_timer() {
        let mut q = Queue::default();
        let mut r = cmd("command");
        r.late = true;
        r.serial = 3;
        q.entries.push(r);
        q.resolve(&json!(1));
        q.finish();
        assert!(q.act(3, Action::Expire).is_none());
        assert!(q.act(3, Action::Allow).is_some());
        assert!(q.act(3, Action::Decline).is_none());
    }
}
