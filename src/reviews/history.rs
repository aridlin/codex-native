//! A window-local, account-scoped record. Keep only the backend's public
//! assessment and a description of the operation. Don't save argument lists,
//! form values, terminal input, raw commands, permission objects or patches.
use super::{Review, panel::Panel};
use crate::{Alert, Client, transcript::string};
use gtk::{glib, prelude::*};
use serde_json::Value;
use std::{collections::VecDeque, rc::Weak};

const LIMIT: usize = 100;
pub(super) const CHECKING: &str = "Checking";

pub(super) struct Decision {
    pub serial: u64,
    pub thread: String,
    auto_id: Option<(String, String)>,
    pub status: &'static str,
    pub title: &'static str,
    pub details: String,
    pub time: String,
}

impl Decision {
    pub fn automatic(&self) -> bool {
        self.auto_id.is_some()
    }
}

#[derive(Default)]
pub struct Decisions {
    next: u64,
    pub(super) recent: VecDeque<Decision>,
    pub(super) panel: Weak<Panel>,
}

fn stamp() -> String {
    glib::DateTime::now_local()
        .and_then(|d| d.format("%H:%M:%S"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn label(value: &Value, size: usize) -> String {
    let source = string(value);
    let mut text = source
        .chars()
        .take(size)
        .map(|c| match c {
            '\n' | '\t' => c,
            _ if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') => {
                '�'
            }
            _ => c,
        })
        .collect::<String>();
    if source.len() > size && source.chars().nth(size).is_some() {
        text.push('…');
    }
    text
}

fn describe(p: &Value) -> (&'static str, String) {
    let a = &p["action"];
    let mut lines = vec![];
    let title = match string(&a["type"]) {
        "command" | "execve" => "Command",
        "writeStdin" => "Terminal input",
        "applyPatch" => {
            if let Some(paths) = a["files"].as_array() {
                lines.push(format!("Files  {}", paths.len()));
            }
            "File changes"
        }
        "requestPermissions" => "Permissions",
        "networkAccess" => {
            lines.push(format!("Host  {}", label(&a["host"], 240)));
            "Network access"
        }
        "mcpToolCall" => {
            lines.push(format!(
                "Tool  {}  /  {}",
                label(&a["server"], 96),
                label(&a["toolName"], 128)
            ));
            "Tool call"
        }
        _ => "Request",
    };
    let review = &p["review"];
    for (field, name) in [
        ("riskLevel", "Risk"),
        ("userAuthorization", "User authorization"),
    ] {
        if review[field].is_string() {
            lines.push(format!("{name}  {}", label(&review[field], 30)));
        }
    }
    if let (Some(a), Some(b)) = (p["startedAtMs"].as_u64(), p["completedAtMs"].as_u64())
        && let Some(duration) = b.checked_sub(a)
    {
        lines.push(format!("Review time  {duration} ms"));
    }
    let rationale = label(&review["rationale"], 4096);
    if !rationale.trim().is_empty() {
        lines.push(String::new());
        lines.push(rationale);
    }
    (title, lines.join("\n"))
}

impl Decisions {
    pub fn close(&mut self) {
        if let Some(window) = std::mem::take(&mut self.panel)
            .upgrade()
            .and_then(|p| p.window.upgrade())
        {
            window.destroy();
        }
    }

    pub fn reset(&mut self) {
        self.close();
        self.recent.clear();
    }

    pub fn end_turn(&mut self, thread: Option<&str>, turn: Option<&str>) {
        for row in &mut self.recent {
            if Some(row.thread.as_str()) == thread
                && row.status == CHECKING
                && row
                    .auto_id
                    .as_ref()
                    .is_some_and(|(id, _)| Some(id.as_str()) == turn)
            {
                row.status = "No decision";
            }
        }
    }

    pub fn manual(&mut self, thread: Option<&str>, review: &Review, status: &'static str) {
        let Some(thread) = thread else { return };
        let title = match review.title {
            "Allow command?" => "Command",
            "Grant permissions for this turn?" => "Turn permissions",
            "Allow network access?" => "Network access",
            "Allow terminal input?" => "Terminal input",
            "Allow file changes?" => "File changes",
            title => title,
        };
        let details = if review.yes["scope"] == "turn" {
            "Scope  Current turn"
        } else {
            "Scope  One request"
        };
        self.next += 1;
        self.recent.push_front(Decision {
            serial: self.next,
            thread: thread.into(),
            auto_id: None,
            status,
            title,
            details: details.into(),
            time: stamp(),
        });
        self.recent.truncate(LIMIT);
    }

    // One target item can have several separate command and network reviews.
    // Key by review ID and turn, even when notifications arrive out of order.
    fn apply(&mut self, p: &Value, complete: bool) -> bool {
        let thread = string(&p["threadId"]);
        let turn = string(&p["turnId"]);
        let id = string(&p["reviewId"]);
        if [thread, turn, id]
            .iter()
            .any(|key| key.is_empty() || key.len() > 512)
        {
            return false;
        }
        let status = match (complete, string(&p["review"]["status"])) {
            (false, _) => CHECKING,
            (true, "approved") => "Approved",
            (true, "denied") => "Denied",
            (true, "aborted") => "Aborted",
            (true, "timedOut") => "Timed out",
            _ => "Unavailable",
        };
        let key = (turn.to_string(), id.to_string());
        let (title, details) = describe(p);
        if let Some(found) = self
            .recent
            .iter_mut()
            .find(|r| r.thread == thread && r.auto_id.as_ref() == Some(&key))
        {
            if found.status != CHECKING || !complete {
                return false;
            }
            found.title = title;
            found.status = status;
            found.details = details;
        } else {
            self.next += 1;
            self.recent.push_front(Decision {
                serial: self.next,
                thread: thread.into(),
                auto_id: Some(key),
                status,
                title,
                details,
                time: stamp(),
            });
            self.recent.truncate(LIMIT);
        }
        status == "Denied"
    }
}

impl Client {
    pub fn auto_review(&mut self, p: &Value, complete: bool) {
        if self.active.id.as_deref() != p["threadId"].as_str()
            || self.active.turn.as_deref() != p["turnId"].as_str()
        {
            return;
        }
        if self.decisions.apply(p, complete) {
            Alert::Denied.send(self);
        }
        self.refresh_approvals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn example(id: &str) -> Value {
        json!({"threadId":"ta","turnId":"tr","reviewId":id,"targetItemId":"shared",
            "action":{"type":"command","command":"omitted-command","cwd":"/private"},
            "review":{"status":"denied","riskLevel":"high","userAuthorization":"low","rationale":"Target changed."},
            "startedAtMs":1234,"completedAtMs":2345})
    }

    #[test]
    fn one_decision_even_for_reordered_repeated_events() {
        let mut d = Decisions::default();
        let p = example("first");
        assert!(!d.apply(&p, false));
        assert!(d.apply(&p, true));
        assert!(!d.apply(&p, false));
        assert!(!d.apply(&p, true));
        assert_eq!(d.recent.len(), 1);
        assert!(d.apply(&example("second"), true));
        let mut other = p.clone();
        other["threadId"] = json!("tb");
        assert!(d.apply(&other, true));
        assert_eq!(d.recent.len(), 3);
        let row = d.recent.back().unwrap();
        assert_eq!(row.status, "Denied");
        assert!(row.details.contains("1111 ms") && row.details.contains("Target changed."));
        assert!(!row.details.contains("omitted-command") && !row.details.contains("/private"));
    }

    #[test]
    fn records_are_bounded_and_clear_with_the_account() {
        let mut d = Decisions::default();
        assert!(!d.apply(&example(""), true));
        for n in 0..110 {
            d.apply(&example(&n.to_string()), false);
        }
        assert_eq!(d.recent.len(), LIMIT);
        d.end_turn(Some("tb"), Some("tr"));
        assert_eq!(d.recent[0].status, CHECKING);
        d.end_turn(Some("ta"), Some("tr"));
        assert_eq!(d.recent[0].status, "No decision");
        d.reset();
        assert_eq!(d.recent.len(), 0);
    }

    #[test]
    fn untrusted_descriptions_are_plain_and_limited() {
        let mut p = example("one");
        p["action"] = json!({"type":"writeStdin","stdin":"secret"});
        p["review"]["rationale"] = json!(format!("A\0\u{202e}{}", "ō".repeat(8192)));
        let (_, detail) = describe(&p);
        assert!(
            !detail.contains("secret") && !detail.contains('\0') && !detail.contains('\u{202e}')
        );
        assert!(detail.chars().count() < 4300 && detail.ends_with('…'));
    }
}
