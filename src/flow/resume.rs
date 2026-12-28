//! An idle server can begin processing persisted messages on thread/resume.
//! Inspect first. Loading history or looking at a queue must never start it.
use super::{Client, Event, Phase, Request, Value, emit, glib, json, server_queue};

#[derive(Debug, PartialEq)]
enum Queue {
    Clear,
    Pending,
    Unknown,
}

fn inspect(reply: &Value) -> Queue {
    if !reply["error"].is_null() {
        // Older app servers without the queue API cannot hold these messages.
        return if reply["error"]["code"] == -32601 {
            Queue::Clear
        } else {
            Queue::Unknown
        };
    }
    let result = &reply["result"];
    match result["data"].as_array() {
        Some(rows) if !rows.is_empty() => Queue::Pending,
        Some(_) if result["nextCursor"].is_null() => Queue::Clear,
        _ => Queue::Unknown,
    }
}

impl Client {
    pub fn check_before_resume(&mut self, args: Value) {
        let token = self.serial + 1;
        let params = json!({"threadId": self.active.id, "limit": 1});
        self.request(
            Request::QueueCheck(self.login, args),
            "thread/queue/list",
            params,
        );
        let tx = self.active.tx.clone();
        glib::timeout_add_seconds_local_once(10, move || {
            emit(&tx, Event::QueueCheckTimeout(token))
        });
    }

    pub fn queue_checked(&mut self, login: u64, args: Value, v: &Value) {
        if self.login != login
            || self.active.phase != Phase::Starting
            || self.active.attached
            || self.active.id.is_none()
            || self.active.id.as_deref() != args["threadId"].as_str()
        {
            return;
        }
        match inspect(v) {
            Queue::Clear => self.request(Request::Attach, "thread/resume", args),
            Queue::Pending => {
                self.finish();
                self.ui.message(
                    "Earlier messages could start first. Check /serverqueue before sending again.",
                    true,
                );
                self.server_queue_action(server_queue::Action::Open);
            }
            Queue::Unknown => {
                self.finish();
                self.ui.message(
                    "Could not check the server queue. Nothing sent. Try again.",
                    true,
                );
            }
        }
    }

    pub fn queue_check_timeout(&mut self, token: u64) {
        if self.tasks.requests.get(&token) == Some(&self.active.tx.page)
            && matches!(self.pending.get(&token), Some(Request::QueueCheck(..)))
            && let Some(Request::QueueCheck(login, args)) = self.pending.remove(&token)
        {
            self.tasks.requests.remove(&token);
            self.queue_checked(login, args, &Value::Null);
        }
    }

    // Before turn/start an unsolicited turn can only be someone else's.
    // Invalidate the pending reply before taking over the incoming turn.
    pub fn cancel_pending_resume(&mut self) -> bool {
        if self.active.phase != Phase::Starting || self.active.attached || self.active.id.is_none()
        {
            return false;
        }
        let Some(token) = self.tasks.requests.iter().find_map(|(&k, &page)| {
            (page == self.active.tx.page
                && matches!(
                    self.pending.get(&k),
                    Some(Request::QueueCheck(..) | Request::Attach)
                ))
            .then_some(k)
        }) else {
            return false;
        };
        self.pending.remove(&token);
        self.tasks.requests.remove(&token);
        self.finish();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_clear_snapshot_or_a_legacy_backend_can_resume() {
        assert_eq!(
            inspect(&json!({"result":{"data":[],"nextCursor":null}})),
            Queue::Clear
        );
        assert_eq!(inspect(&json!({"error":{"code":-32601}})), Queue::Clear);
        assert_eq!(
            inspect(&json!({"result":{"data":[{"id":"earlier"}]}})),
            Queue::Pending
        );
        for reply in [
            Value::Null,
            json!({"result":{}}),
            json!({"error":{"code":-32000}}),
            json!({"result":{"data":[],"nextCursor":"more"}}),
        ] {
            assert_eq!(inspect(&reply), Queue::Unknown);
        }
    }
}
