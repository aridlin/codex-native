//! Change an attached chat's sandbox between turns. An update acknowledges
//! receipt only. Its notification is optional and may lag a later request,
//! so read back the loaded thread before enabling the composer again.
use crate::{Client, Event, Phase, Request as Rpc, emit, server::Reviewer};
use gtk::glib;
use serde_json::{Value, json};

#[derive(Default)]
pub struct State {
    confirmed: Option<bool>,
    pending: Option<u64>,
}

impl State {
    pub fn checking(&self) -> bool {
        self.pending.is_some()
    }

    pub fn confirm(&mut self, write: bool) {
        self.confirmed = Some(write);
        self.pending = None;
    }
}

pub struct Request {
    token: u64,
    login: u64,
    thread: String,
    cwd: String,
    reviewer: Reviewer,
    write: bool,
    verify: bool,
}

impl Request {
    fn params(&self) -> Value {
        let sandbox = if self.write {
            json!({"type":"workspaceWrite","networkAccess":false,"writableRoots":[],
                "excludeTmpdirEnvVar":false,"excludeSlashTmp":false})
        } else {
            json!({"type":"readOnly","networkAccess":false})
        };
        json!({"threadId":self.thread,"sandboxPolicy":sandbox,
               "approvalPolicy":"on-request","approvalsReviewer":self.reviewer.wire()})
    }

    fn matches(&self, result: &Value) -> bool {
        let sandbox = &result["sandbox"];
        result["thread"]["id"] == self.thread
            && result["cwd"] == self.cwd
            && result["thread"]["status"]["type"] != "active"
            && result["activePermissionProfile"].is_null()
            && crate::server::check_session(result, self.write, self.reviewer).is_ok()
            && sandbox["networkAccess"] == false
            && (!self.write
                || (sandbox["writableRoots"]
                    .as_array()
                    .is_some_and(|roots| roots.is_empty())
                    && result["runtimeWorkspaceRoots"]
                        .as_array()
                        .is_some_and(|roots| roots.len() == 1 && roots[0] == self.cwd)))
    }
}

impl Client {
    fn access_ready(&self) -> bool {
        self.ready
            && self.server.connected()
            && !self.web.active
            && !self.active.incoming
            && self.active.turn.is_none()
            && !self.active.goal.active()
            && !self.active.goal.busy()
            && !self.active.goal.checking()
    }

    pub fn access_enabled(&self) -> bool {
        self.visible_page()
            && self.active.phase == Phase::Idle
            && self.active.access.pending.is_none()
            && self.access_ready()
            && self.can_navigate()
    }

    pub fn access_changed(&mut self, write: bool) {
        if !self.active.attached
            || self.active.access.confirmed == Some(write)
            || self.ui.mode.selected() != u32::from(write)
        {
            return;
        }
        if !self.access_enabled() {
            if self.active.access.pending.is_none() {
                self.ui
                    .mode
                    .set_selected(u32::from(self.active.access.confirmed.unwrap_or(false)));
            }
            return;
        }
        let Some(thread) = self.active.id.clone() else {
            return;
        };
        let token = self.serial + 1;
        let op = Request {
            token,
            login: self.login,
            thread,
            cwd: self.active.path.clone(),
            reviewer: self.ui.reviewer(),
            write,
            verify: false,
        };
        let args = op.params();
        self.active.access.pending = Some(token);
        self.active.phase = Phase::Loading;
        self.ui.message("Checking chat access…", false);
        self.request(Rpc::Access(op), "thread/settings/update", args);
        let tx = self.active.tx.clone();
        glib::timeout_add_seconds_local_once(12, move || emit(&tx, Event::AccessTimeout(token)));
    }

    pub fn access_reply(&mut self, mut op: Request, v: &Value) {
        if self.active.access.pending != Some(op.token) {
            return;
        }
        let result = &v["result"];
        if self.active.phase != Phase::Loading
            || !self.active.attached
            || !self.access_ready()
            || self.login != op.login
            || self.active.id.as_ref() != Some(&op.thread)
            || self.active.path != op.cwd
            || self.ui.reviewer() != op.reviewer
            || self.ui.mode.selected() != u32::from(op.write)
            || !v["error"].is_null()
            || !result.is_object()
        {
            self.access_interrupted();
            return;
        }
        if !op.verify {
            op.verify = true;
            // Do not supply sandbox or cwd overrides on verification.
            let args = json!({"threadId":op.thread,"excludeTurns":true});
            self.request(Rpc::Access(op), "thread/resume", args);
        } else if op.matches(result) {
            self.active.access.confirm(op.write);
            self.active.phase = Phase::Idle;
            self.ui.message(
                if op.write {
                    "Workspace write enabled for this chat."
                } else {
                    "This chat is now read only."
                },
                false,
            );
        } else {
            self.access_interrupted();
        }
    }

    pub fn access_timeout(&mut self, token: u64) {
        if self.active.access.pending == Some(token) {
            self.access_interrupted();
        }
    }

    pub fn access_interrupted(&mut self) {
        let Some(token) = self.active.access.pending else {
            return;
        };
        if let Some(id) = self
            .pending
            .iter()
            .find_map(|(&id, r)| matches!(r, Rpc::Access(op) if op.token == token).then_some(id))
        {
            self.pending.remove(&id);
            self.tasks.requests.remove(&id);
        }
        self.active.access = State::default();
        self.active.attached = false;
        self.ui.mode.set_selected(0);
        if self.active.phase == Phase::Loading {
            self.active.phase = Phase::Idle;
        }
        self.ui.message(
            "Could not verify access. Read only selected. Your draft is unchanged.",
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(write: bool) -> Request {
        Request {
            token: 1,
            login: 2,
            thread: "t".into(),
            cwd: "/work".into(),
            write,
            reviewer: Reviewer::Automatic,
            verify: true,
        }
    }

    #[test]
    fn verify_thread_access_and_review_after_update() {
        for write in [false, true] {
            let op = change(write);
            let mut r = json!({"thread":{"id":"t","status":{"type":"idle"}},"cwd":"/work",
                "sandbox":op.params()["sandboxPolicy"],"runtimeWorkspaceRoots":["/work"],
                "approvalPolicy":"on-request","approvalsReviewer":"auto_review"});
            assert!(op.matches(&r));
            assert!(!change(!write).matches(&r));
            assert!(!op.matches(&json!({})));
            for (p, value) in [
                ("/thread/id", "other"),
                ("/cwd", "/other"),
                ("/thread/status/type", "active"),
                ("/approvalPolicy", "never"),
                ("/approvalsReviewer", "user"),
            ] {
                let mut other = r.clone();
                *other.pointer_mut(p).unwrap() = json!(value);
                assert!(!op.matches(&other));
            }
            r["sandbox"]["networkAccess"] = json!(true);
            assert!(!op.matches(&r));
        }
    }

    #[test]
    fn do_not_accept_additional_write_roots() {
        let op = change(true);
        let mut r = json!({"thread":{"id":"t"},"cwd":"/work","sandbox":op.params()["sandboxPolicy"],
            "approvalPolicy":"on-request","approvalsReviewer":"auto_review","runtimeWorkspaceRoots":["/work","/other"]});
        assert!(!op.matches(&r));
        r["runtimeWorkspaceRoots"] = json!(["/work"]);
        r["sandbox"]["writableRoots"] = json!(["/other"]);
        assert!(!op.matches(&r));
    }
}
