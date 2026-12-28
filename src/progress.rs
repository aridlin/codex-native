//! A live view of this page's latest Codex turn. No history polling or disk
//! cache. The existing notification router checks thread and turn identity.
mod panel;
use crate::{
    Event, Sender, emit,
    transcript::{string, tool_label},
    turn_view::Steps,
};
use gtk::{glib, prelude::*};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

const KEEP: usize = 40;

fn elapsed(seconds: u64) -> String {
    if seconds < 3600 {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

struct Entry {
    review: bool,
    id: String,
    time: u64,
    label: String,
    state: &'static str,
}

struct Run {
    since: Instant,
    ended: Option<(u64, &'static str)>,
    steps: Steps,
    explanation: String,
    recent: VecDeque<Entry>,
}

impl Run {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            ended: None,
            steps: Steps::default(),
            explanation: String::new(),
            recent: VecDeque::new(),
        }
    }

    fn clock(&self) -> String {
        elapsed(
            self.ended
                .map_or_else(|| self.since.elapsed().as_secs(), |v| v.0),
        )
    }

    fn finish(&mut self, status: &'static str) {
        if self.ended.is_none() {
            self.ended = Some((self.since.elapsed().as_secs(), status));
            for item in &mut self.recent {
                if item.state == "RUNNING" {
                    item.state = "ENDED";
                }
            }
        }
    }

    fn record(&mut self, method: &str, p: &Value) -> bool {
        if self.ended.is_some() {
            return false;
        }
        let (review, id, label, state) = match method {
            "turn/plan/updated" => {
                self.steps = Steps::parse(&p["plan"]);
                self.explanation = string(&p["explanation"])
                    .chars()
                    .take(2048)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                return true;
            }
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let label = tool_label(item, false);
                if label.is_empty() {
                    return false;
                }
                let state = if method == "item/started" {
                    "RUNNING"
                } else {
                    match string(&item["status"]) {
                        "failed" => "FAILED",
                        "declined" => "DECLINED",
                        "cancelled" | "canceled" | "interrupted" => "STOPPED",
                        _ if item["exitCode"].as_i64().is_some_and(|c| c != 0)
                            || item["success"] == false
                            || !item["error"].is_null() =>
                        {
                            "FAILED"
                        }
                        _ => "DONE",
                    }
                };
                (false, string(&item["id"]), label, state)
            }
            "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
                let state = match string(&p["review"]["status"]) {
                    "approved" => "ALLOWED",
                    "denied" => "DENIED",
                    "aborted" => "ABORTED",
                    "timedOut" => "TIMEOUT",
                    _ if method.ends_with("/started") => "RUNNING",
                    _ => "ENDED",
                };
                (true, string(&p["reviewId"]), "Auto review".into(), state)
            }
            _ => return false,
        };
        if id.is_empty() || id.len() > 512 {
            return false;
        }
        if let Some(old) = self
            .recent
            .iter_mut()
            .find(|e| e.review == review && e.id == id)
        {
            if state == "RUNNING" || old.state == state {
                return false;
            }
            old.state = state;
            return true;
        }
        if self.recent.len() == KEEP {
            self.recent.pop_back();
        }
        self.recent.push_front(Entry {
            review,
            id: id.into(),
            time: self.since.elapsed().as_secs(),
            label,
            state,
        });
        true
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Attention {
    questions: usize,
    reviews: usize,
    stopping: bool,
}

struct State {
    button: gtk::Button,
    run: RefCell<Option<Run>>,
    tick: RefCell<Option<glib::SourceId>>,
    attention: Cell<Attention>,
    pending_events: Cell<bool>,
    panel: RefCell<Option<panel::Panel>>,
}

impl State {
    fn stop_timer(&self) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
    }
    fn update(&self, changed: bool) {
        let run = self.run.borrow();
        let Some(r) = run.as_ref() else { return };
        let time = r.clock();
        if r.ended.is_none() {
            let count = r.steps.count();
            let caption = if count > 0 {
                format!("{time}  ·  {}/{count}  ›", r.steps.done)
            } else {
                format!("{time}  ›")
            };
            if self.button.label().as_deref() != Some(&caption) {
                self.button.set_label(&caption);
            }
            if changed {
                let hint = if count > 0 {
                    r.steps.current.as_str()
                } else {
                    "Recent activity"
                };
                self.button
                    .set_tooltip_text(Some(&format!("Turn progress  ·  F4\n{hint}")));
            }
        }
        if let Some(panel) = self.panel.borrow().as_ref() {
            panel.update(
                r,
                self.attention.get(),
                &time,
                changed,
                self.pending_events.replace(false),
            );
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.stop_timer();
    }
}

pub struct Progress(Rc<State>);

impl Progress {
    pub fn new(footer: &gtk::Box, tx: &Sender) -> Self {
        let button = gtk::Button::new();
        button.add_css_class("turn-clock");
        button.set_focusable(false);
        button.set_visible(false);
        button.update_property(&[gtk::accessible::Property::Label("Turn progress")]);
        let tx = tx.clone();
        button.connect_clicked(move |_| emit(&tx, Event::Progress));
        footer.append(&button);
        Self(Rc::new(State {
            button,
            run: RefCell::default(),
            panel: RefCell::default(),
            tick: RefCell::default(),
            attention: Cell::default(),
            pending_events: Cell::new(false),
        }))
    }

    pub fn begin(&self) {
        let s = &self.0;
        s.stop_timer();
        s.run.replace(Some(Run::new()));
        s.attention.set(Attention::default());
        s.button.set_visible(true);
        s.update(true);
        let weak = Rc::downgrade(s);
        let timer = glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(s) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if s.button.is_mapped() || s.panel.borrow().is_some() {
                s.update(false);
            }
            glib::ControlFlow::Continue
        });
        s.tick.replace(Some(timer));
    }

    pub fn notify(&self, method: &str, p: &Value) {
        if method == "turn/completed" {
            let result = match string(&p["turn"]["status"]) {
                "interrupted" => "STOPPED",
                "failed" => "FAILED",
                "completed" if p["turn"]["error"].is_null() => "COMPLETED",
                _ if !p["turn"]["error"].is_null() => "FAILED",
                _ => "ENDED",
            };
            self.finish(result);
        } else if self
            .0
            .run
            .borrow_mut()
            .as_mut()
            .is_some_and(|r| r.record(method, p))
        {
            if method == "turn/plan/updated" {
                self.0.update(true);
            } else {
                // A burst of commands should not rebuild GTK rows for every
                // start/finish pair. The visible clock drains these changes.
                self.0.pending_events.set(true);
            }
        }
    }

    pub fn attention(&self, questions: usize, reviews: usize, stopping: bool) {
        let next = Attention {
            questions,
            reviews,
            stopping,
        };
        if self.0.attention.replace(next) != next {
            self.0.update(false);
        }
    }

    pub fn finish(&self, status: &'static str) {
        let s = &self.0;
        if s.tick.borrow().is_none() {
            return;
        }
        s.stop_timer();
        if let Some(r) = s.run.borrow_mut().as_mut() {
            r.finish(status);
        }
        s.button.set_visible(false);
        s.update(true);
    }

    pub fn dismiss(&self) {
        self.0.panel.take();
    }

    pub fn reset(&self) {
        self.dismiss();
        self.0.stop_timer();
        self.0.button.set_visible(false);
        self.0.run.take();
    }

    pub fn open(&self, parent: &gtk::ApplicationWindow, title: &str, tx: &Sender) -> bool {
        let s = &self.0;
        if s.run.borrow().is_none() {
            return false;
        }
        if s.panel.borrow().is_none() {
            s.panel
                .replace(Some(panel::Panel::new(parent, title, tx, Rc::downgrade(s))));
            s.update(true);
        }
        if let Some(panel) = s.panel.borrow().as_ref() {
            panel.window.present();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn short_and_long_clocks() {
        assert_eq!(elapsed(0), "0:00");
        assert_eq!(elapsed(65), "1:05");
        assert_eq!(elapsed(3599), "59:59");
        assert_eq!(elapsed(3672), "1:01:12");
        assert_eq!(elapsed(360_000), "100:00:00");
    }

    #[test]
    fn latest_steps_replace_the_previous_plan_and_can_be_cleared() {
        let mut r = Run::new();
        assert!(r.record(
            "turn/plan/updated",
            &json!({
                "plan":[{"step":"Count","status":"completed"},{"step":"Map","status":"inProgress"}],
                "explanation":"Notes\nfor today"
            })
        ));
        assert_eq!(
            (r.steps.done, r.steps.count(), r.steps.current.as_str()),
            (1, 2, "Map")
        );
        assert_eq!(r.explanation, "Notes for today");
        r.record("turn/plan/updated", &json!({"plan":[]}));
        assert_eq!(r.steps.count(), 0);
        assert!(r.explanation.is_empty());
    }

    #[test]
    fn command_and_review_lifetimes_are_independent() {
        let mut r = Run::new();
        let start = json!({"item":{"id":"a","type":"commandExecution","command":"ls -al"}});
        assert!(r.record("item/started", &start));
        assert!(r.record(
            "item/autoApprovalReview/started",
            &json!({"reviewId":"a","review":{"status":"inProgress"}})
        ));
        assert!(r.record(
            "item/autoApprovalReview/completed",
            &json!({"reviewId":"a","review":{"status":"denied"}})
        ));
        let failure = json!({"item":{"id":"a","type":"commandExecution","exitCode":1,"command":"ls -al","aggregatedOutput":"ignored"}});
        assert!(r.record("item/completed", &failure));
        assert!(!r.record("item/started", &start));
        assert_eq!(r.recent.len(), 2);
        assert_eq!(r.recent[0].state, "DENIED");
        assert_eq!(r.recent[1].state, "FAILED");
        assert!(!r.recent[1].label.contains("ignored"));
    }

    #[test]
    fn history_is_bounded_and_late_events_cannot_revive_finished_turns() {
        let mut r = Run::new();
        for n in 0..KEEP + 5 {
            assert!(r.record(
                "item/started",
                &json!({"item":{"id":n.to_string(),"type":"webSearch","query":"owls"}})
            ));
        }
        assert_eq!(r.recent.len(), KEEP);
        assert_eq!(r.recent.back().unwrap().id, "5");
        assert!(!r.record(
            "item/completed",
            &json!({"item":{"id":"a","type":"agentMessage","text":"ignored"}})
        ));
        r.finish("STOPPED");
        r.finish("COMPLETED");
        assert_eq!(r.ended.unwrap().1, "STOPPED");
        assert!(r.recent.iter().all(|e| e.state == "ENDED"));
        assert!(!r.record("turn/plan/updated", &json!({"plan":[{"step":"unrelated"}]})));
    }
}
