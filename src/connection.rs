//! A new app-server process has its own request IDs and no attached chats.
//! Reconnect reads account and saved state only. Sending, steering, resuming
//! goals or running the queue always needs a new, explicit user action.
use crate::{Client, Event, Phase, Request, Sender, emit, icons, server, ui};
use gtk::{glib, prelude::*};
use serde_json::Value;

pub struct Banner {
    pub row: gtk::Box,
    text: gtk::Label,
    retry: gtk::Button,
    reload: gtk::Button,
    close: gtk::Button,
}
impl Banner {
    pub fn new(tx: &Sender) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_visible(false);
        row.add_css_class("connection");
        let text = ui::short("");
        text.add_css_class("title");
        let retry = gtk::Button::with_label("RECONNECT  ·  Ctrl Shift L");
        let reload = gtk::Button::with_label("RELOAD MESSAGES");
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Keep current messages"));
        let t = tx.clone();
        retry.connect_clicked(move |_| emit(&t, Event::Reconnect));
        let t = tx.clone();
        reload.connect_clicked(move |_| emit(&t, Event::Reload));
        let t = tx.clone();
        close.connect_clicked(move |_| emit(&t, Event::Acknowledge));
        row.append(&text);
        for b in [&retry, &reload, &close] {
            row.append(b)
        }
        Self {
            row,
            text,
            retry,
            reload,
            close,
        }
    }
    fn offline(&self, message: &str, busy: bool) {
        self.row.set_visible(true);
        self.text.set_text(message);
        self.text.set_tooltip_text(Some(message));
        self.retry.set_visible(!busy);
        self.reload.set_visible(false);
        self.close.set_visible(false);
    }
    pub fn status(&self, interrupted: bool, saved: bool, idle: bool) {
        self.row.set_visible(interrupted);
        if !interrupted {
            return;
        }
        self.retry.set_visible(false);
        self.reload.set_visible(saved);
        self.reload.set_sensitive(idle);
        self.close.set_visible(true);
        let text = if saved {
            "Session interrupted. Check saved messages before retrying."
        } else {
            "Session interrupted. Check Recent before retrying."
        };
        self.text.set_text(text);
        self.text.set_tooltip_text(Some(text));
    }
}

impl Client {
    pub fn connect(&mut self, initial: bool) {
        if self.ready || self.server.connected() {
            return;
        }
        let tx = self.active.tx.for_page(0);
        let generation = match self.server.connect(tx.channel.clone()) {
            Ok(g) => g,
            Err(e) => {
                let reason = match e.kind() {
                    std::io::ErrorKind::NotFound => {
                        "Codex not found. Install the CLI or check CODEX_NATIVE_BIN."
                    }
                    std::io::ErrorKind::PermissionDenied => {
                        "Cannot launch Codex. Check the executable permissions."
                    }
                    _ => "Cannot launch the Codex backend. Check your installation.",
                };
                self.disconnected(reason);
                return;
            }
        };
        if !initial {
            self.ui
                .connection
                .offline("Reconnecting to Codex and checking the account…", true);
        }
        self.ui.account.set_text("Connecting…");
        self.request(Request::Init, "initialize", server::hello());
        glib::timeout_add_seconds_local_once(20, move || {
            emit(&tx, Event::ConnectTimeout(generation))
        });
    }
    fn detach(&mut self) {
        if self.web.active {
            return;
        }
        if matches!(
            self.active.phase,
            Phase::Starting | Phase::Running | Phase::Stopping
        ) || self.active.goal.running()
        {
            crate::Alert::Disconnected.send(self);
        }
        self.active.interrupted |= self.active.phase != Phase::Idle || self.active.goal.retain();
        if self.active.phase == Phase::Loading {
            // The previous request may never have painted the selected thread.
            self.active.receipts.reset_view();
        }
        self.access_interrupted();
        self.active.access = Default::default();
        self.active.attached = false;
        self.active.active_model.clear();
        self.active.plan_sent = false;
        self.active.staged.clear();
        self.active.browser.reset();
        self.ui.browser.set_active(false);
        self.ui.suggestions.reset();
        self.active.goal.reset();
        self.active.terminals.reset();
        self.active.git_changes.reset();
        self.active.agents.reset();
        self.active.memory.reset();
        self.active.flow.close_manager();
        self.active.tools.reset();
        self.active.skills.reset();
        self.active.reviews.clear();
        self.active.retrying = None;
        self.finish();
    }
    pub fn disconnected(&mut self, reason: &str) {
        self.board.close();
        self.stats.close();
        self.children = Default::default();
        self.export.reset();
        self.sections.reset();
        self.batch.reset();
        self.decisions.reset();
        self.server.disconnect();
        self.close_console();
        self.ready = false;
        self.discard_transport_requests();
        self.index_serial += 1;
        self.ui.history_search.reset();
        self.ui.remote.offline();
        self.ui.sign_in.offline();
        self.ui.usage.unavailable();
        self.ui.account.set_tooltip_text(None);
        self.ui.account.set_text("Offline");
        self.each_page(|c| {
            c.detach();
            c.sync();
        });
        self.ui.connection.offline(reason, false);
    }
    pub fn connected(&mut self, changed: bool) {
        self.each_page(|c| {
            if !c.web.active && c.active.id.is_some() {
                c.goal_read();
            }
            c.sync();
        });
        if changed {
            self.ui
                .message("Account changed. Opened a new chat.", false)
        }
        if !self.web.active
            && (self.ui.connection.retry.has_focus()
                || GtkWindowExt::focus(&self.ui.window).is_none())
        {
            self.ui.prompt.grab_focus();
        }
    }
    pub fn reload_interrupted(&mut self) {
        if !self.foreground
            || !self.ready
            || self.web.active
            || self.active.phase != Phase::Idle
            || !self.active.interrupted
        {
            return;
        }
        if let Some(id) = &self.active.id {
            let args = server::history(id, &Value::Null);
            // Capture the revision selected by the reader. While loading,
            // viewed() is disabled and any newer revision stays unread.
            self.active.receipts.opening(id);
            self.active.phase = Phase::Loading;
            self.ui.message("Reading saved messages…", false);
            self.request(Request::Reload, "thread/turns/list", args);
        }
    }
}

pub fn saved_turns(data: &[Value]) -> bool {
    data.iter()
        .all(|turn| turn["items"].is_array() && turn["id"].is_string())
        && data.iter().any(|turn| {
            turn["items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        })
}

fn valid_account(value: &Value) -> bool {
    if value["account"].is_null() {
        return value["requiresOpenaiAuth"].is_boolean();
    }
    value["account"]["type"]
        .as_str()
        .is_some_and(|kind| !kind.trim().is_empty())
        && (value["userId"].is_null() || value["userId"].is_string())
}

// A freshly started server can report the account before workspace routing
// is ready. Don't discard or reattach drafts on an incomplete identity.
pub fn verified(previous: &Value, current: &Value) -> bool {
    if !valid_account(current) {
        return false;
    }
    if current["account"]["type"] != "chatgpt" || previous["account"]["type"] != "chatgpt" {
        return true;
    }
    ["/userId", "/workspaceRouting/chatgptAccountId"]
        .iter()
        .all(|key| {
            !previous.pointer(key).is_some_and(Value::is_string)
                || current
                    .pointer(key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn incomplete_routing_cannot_erase_or_reattach_a_draft() {
        let account = json!({"account":{"type":"chatgpt"},"userId":"a","workspaceRouting":{"chatgptAccountId":"1"}});
        let pending = json!({"account":{"type":"chatgpt"},"userId":"a"});
        assert!(verified(&pending, &account));
        assert!(!verified(&account, &pending));
        assert!(!verified(&pending, &json!({"account":{"type":"chatgpt"}})));
        assert!(verified(
            &account,
            &json!({"account":null,"requiresOpenaiAuth":true})
        ));
    }
    #[test]
    fn verify_account_before_restoring_a_transport() {
        for value in [
            json!({}),
            json!({"account":null}),
            json!({"account":"chatgpt"}),
            json!({"account":{},"requiresOpenaiAuth":true}),
            json!({"requiresOpenaiAuth": "false"}),
        ] {
            assert!(!valid_account(&value));
        }
        for value in [
            json!({"requiresOpenaiAuth":false}),
            json!({"account":null,"requiresOpenaiAuth":true}),
            json!({"account":{"type":"chatgpt"},"userId":"one"}),
            json!({"account":{"type":"apiKey"}}),
        ] {
            assert!(valid_account(&value));
        }
    }
}
