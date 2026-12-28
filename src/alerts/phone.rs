//! A short in-memory backlog covers mobile network drops. A fresh subscription
//! starts at the head. Never forward a transcript, tool input or desktop banner.
use super::{Alert, Router};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

struct Notice {
    at: Instant,
    chat: String,
    kind: Alert,
    serial: u64,
}

pub(super) struct Feed {
    session: String,
    next: u64,
    recent: VecDeque<Notice>,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            session: gtk::glib::uuid_string_random().to_string(),
            next: 0,
            recent: VecDeque::new(),
        }
    }
}

impl Feed {
    pub(super) fn push(&mut self, kind: Alert, id: &str) {
        if !crate::inbox::valid_id(id) {
            return;
        }
        self.next += 1;
        self.recent.push_back(Notice {
            at: Instant::now(),
            chat: id.into(),
            kind,
            serial: self.next,
        });
        if self.recent.len() > 64 {
            self.recent.pop_front();
        }
    }

    fn snapshot(&self, cursor: &str) -> Value {
        let since = cursor
            .split_once('/')
            .filter(|(session, _)| *session == self.session)
            .and_then(|(_, n)| n.parse::<u64>().ok())
            .unwrap_or(self.next);
        let mut events = Vec::new();
        for row in self.recent.iter().rev().take_while(|r| r.serial > since) {
            if row.at.elapsed() > Duration::from_secs(300) {
                break;
            }
            let (category, title, _) = row.kind.message();
            events.push(json!({"chat":row.chat,"category":category,"title":title}));
        }
        events.reverse();
        json!({"cursor":format!("{}/{}", self.session, self.next),"events":events})
    }
}

impl Router {
    pub(crate) fn phone_since(&self, cursor: &str) -> Value {
        self.0.borrow().phone.snapshot(cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_events_in_order_for_this_account() {
        let mut f = Feed::default();
        f.push(Alert::Done, "first");
        let base = f.snapshot("");
        assert_eq!(base["events"], json!([]));
        f.push(Alert::Question, "second");
        f.push(Alert::Approval, "second");
        f.push(Alert::Done, "invalid chat");
        let next = f.snapshot(base["cursor"].as_str().unwrap());
        assert_eq!(
            next["events"],
            json!([
                {"chat":"second","category":"questions","title":"Codex has a question"},
                {"chat":"second","category":"approvals","title":"Permission requested"}
            ])
        );
        for cursor in [next["cursor"].as_str().unwrap(), "bad", "other/0"] {
            assert_eq!(f.snapshot(cursor)["events"], json!([]));
        }
        let mut new = Feed::default();
        new.push(Alert::Done, "third");
        assert_eq!(
            new.snapshot(base["cursor"].as_str().unwrap())["events"],
            json!([])
        );
    }
    #[test]
    fn stale_events_and_overflow_are_dropped() {
        let mut f = Feed::default();
        let base = f.snapshot("");
        let cursor = base["cursor"].as_str().unwrap();
        f.push(Alert::Failed, "thread");
        f.recent[0].at -= Duration::from_secs(301);
        assert_eq!(f.snapshot(cursor)["events"], json!([]));
        for _ in 0..70 {
            f.push(Alert::Done, "thread");
        }
        assert_eq!(f.snapshot(cursor)["events"].as_array().unwrap().len(), 64);
    }
}
