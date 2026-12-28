//! GTK accepting text is not proof of delivery. Keep just the last phone
//! request per conversation. A reconnect can read its outcome without sending
//! again. Do not retain or transmit the text of the desktop draft.
use super::wire;
use serde_json::{Value, json};

#[derive(Default, Debug, PartialEq)]
enum Status {
    #[default]
    None,
    Starting,
    Steering(u64),
    Sent,
    Failed,
}
#[derive(Default)]
pub(crate) struct Delivery {
    id: String,
    status: Status,
    fingerprint: String,
}
impl Delivery {
    pub fn matches(&self, ticket: &str) -> bool {
        !ticket.is_empty() && ticket == self.id
    }
    pub fn starting(&mut self, id: &str, text: &str, file: Option<&str>) {
        *self = Self {
            id: id.into(),
            status: Status::Starting,
            fingerprint: signature(text, file),
        };
    }
    pub fn steering(&mut self, token: u64) {
        if self.status == Status::Starting {
            self.status = Status::Steering(token)
        }
    }
    pub fn turn_started(&mut self) {
        if self.status == Status::Starting {
            self.status = Status::Sent
        }
    }
    pub fn steer_reply(&mut self, token: u64, ok: bool) {
        if self.status == Status::Steering(token) {
            self.status = if ok { Status::Sent } else { Status::Failed }
        }
    }
    pub fn fail_pending(&mut self) {
        if matches!(self.status, Status::Starting | Status::Steering(_)) {
            self.status = Status::Failed
        }
    }
    pub fn state(&self) -> Value {
        let status = match self.status {
            Status::None => return Value::Null,
            Status::Starting | Status::Steering(_) => "pending",
            Status::Sent => "sent",
            Status::Failed => "unconfirmed",
        };
        json!({"ticket":self.id,"status":status})
    }
    pub fn may_reuse(&self, old: &str, text: &str, file: Option<&str>) -> bool {
        self.status == Status::Failed
            && self.id == old
            && !old.is_empty()
            && self.fingerprint == signature(text, file)
    }
}
fn signature(text: &str, file: Option<&str>) -> String {
    wire::hash(json!([text, file]).to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_phone_ticket_can_recover_a_newly_started_chat() {
        let mut d = Delivery::default();
        assert!(!d.matches(""));
        d.starting("one", "hello", None);
        d.turn_started();
        assert!(d.matches("one"));
        assert!(!d.matches("two"));
        assert!(!d.matches(""));
    }
    #[test]
    fn no_success_until_the_matching_backend_ack() {
        let mut d = Delivery::default();
        d.starting("one", "hello", None);
        d.steering(27);
        d.steer_reply(26, true);
        d.turn_started();
        assert_eq!(d.state()["status"], "pending");
        d.steer_reply(27, true);
        d.fail_pending();
        assert_eq!(d.state()["status"], "sent");
        d.starting("two", "hello", None);
        d.fail_pending();
        d.turn_started();
        assert_eq!(d.state(), json!({"ticket":"two","status":"unconfirmed"}));
        assert!(!d.may_reuse("one", "hello", None));
        d.starting("three", "hello", None);
        d.turn_started();
        d.fail_pending();
        assert_eq!(d.state()["status"], "sent");
    }
    #[test]
    fn no_replacement_after_local_edits_or_attachment_changes() {
        let mut d = Delivery::default();
        d.starting("a", "hello", Some("/uploaded/file"));
        assert!(!d.may_reuse("a", "hello", Some("/uploaded/file")));
        d.fail_pending();
        assert!(d.may_reuse("a", "hello", Some("/uploaded/file")));
        assert!(!d.may_reuse("a", "hello!", Some("/uploaded/file")));
        assert!(!d.may_reuse("a", "hello", Some("/new/file")));
        assert!(!d.may_reuse("a", "hello", None));
        assert!(!d.state().to_string().contains("hello"));
    }
}
