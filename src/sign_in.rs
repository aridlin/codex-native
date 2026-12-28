//! The Codex server owns the OAuth flow, callback listener and credentials.
//! Hand its official authorization URL directly to GTK on explicit request.
//! Never display the URL, login ID, or provider error messages.
use crate::{
    Event, Sender, emit,
    press::{self, Style},
    ui::label,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, gio, glib,
    prelude::*,
};
use serde_json::{Value, json};

pub enum Action {
    Open,
    Start,
    Close,
    Timeout(u64),
    BrowserFailed(u64),
    Cleanup(u64, String),
}

pub enum Request {
    Start(u64, u64),
    Cancel(u64, &'static str),
    Cleanup,
}

type Rpc = (Request, &'static str, Value);

/// A login request can outlive the dialog, including while its server is
/// starting up a listener. Keep transport and per-step generations separate.
#[derive(Default)]
enum Step {
    #[default]
    Idle,
    Starting,
    Waiting(String),
    Canceling,
}

#[derive(Default)]
struct Flow {
    session: u64,
    serial: u64,
    step: Step,
}
impl Flow {
    fn transition(&mut self, step: Step) -> u64 {
        self.serial += 1;
        self.step = step;
        self.serial
    }
    fn reset(&mut self) {
        self.session += 1;
        self.transition(Step::Idle);
    }
    fn matches(&self, id: &str) -> bool {
        matches!(&self.step,Step::Waiting(active) if active==id)
    }
    fn accepts(&self, session: u64, serial: u64) -> bool {
        session == self.session && serial == self.serial && matches!(self.step, Step::Starting)
    }
    fn complete(&mut self, p: &Value) -> Option<bool> {
        if !self.matches(p["loginId"].as_str()?) {
            return None;
        }
        self.transition(Step::Idle);
        Some(p["success"] == true && p["error"].is_null())
    }
    fn cancel(&mut self, reason: &'static str) -> Option<Rpc> {
        let Step::Waiting(id) = std::mem::take(&mut self.step) else {
            self.transition(Step::Idle);
            return None;
        };
        let serial = self.transition(Step::Canceling);
        Some(cancel_request(Request::Cancel(serial, reason), &id))
    }
}
fn cancel_request(request: Request, id: &str) -> Rpc {
    (request, "account/login/cancel", json!({"loginId":id}))
}
fn signed_out(r: &Value) -> bool {
    // The v2 schema permits omitting the optional account when signed out.
    r["account"].is_null() && r["requiresOpenaiAuth"] == true
}
fn login_id(result: &Value) -> Option<&str> {
    result["loginId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && s.bytes().all(|c| c.is_ascii_graphic()))
}
fn authorization_url(result: &Value) -> Option<&str> {
    if result["type"] != "chatgpt" {
        return None;
    }
    let url = result["authUrl"].as_str()?;
    // Check the literal scheme, authority and path as a unit. Do not normalize
    // userinfo, escapes or path components differently from the launcher.
    let query = url.strip_prefix("https://auth.openai.com/oauth/authorize?")?;
    if query.is_empty()
        || url.len() > 16 * 1024
        || !query
            .bytes()
            .all(|c| c.is_ascii_graphic() && !matches!(c, b'#' | b'\\'))
    {
        return None;
    }
    Some(url)
}

pub struct SignIn {
    pub button: gtk::Button,
    window: gtk::Window,
    tx: Sender,
    start: gtk::Button,
    close: gtk::Label,
    status: gtk::Label,
    flow: Flow,
    launcher: Option<gio::Cancellable>,
}

fn key(text: &str, style: Style, tx: &Sender, action: fn() -> Action) -> (gtk::Button, gtk::Label) {
    let button = gtk::Button::new();
    let inner = label(text, "action");
    press::key(&button, &inner, style);
    let send = tx.clone();
    button.connect_clicked(move |_| emit(&send, Event::SignIn(action())));
    (button, inner)
}

impl SignIn {
    pub fn new(parent: &gtk::ApplicationWindow, tx: &Sender) -> Self {
        let button = gtk::Button::new();
        press::key(&button, &label("Sign in", "action"), Style::Key);
        button.set_visible(false);
        button.set_tooltip_text(Some("Sign in to Codex with ChatGPT"));
        let sender = tx.clone();
        button.connect_clicked(move |_| emit(&sender, Event::SignIn(Action::Open)));
        let window = gtk::Window::builder()
            .title("Sign in to Codex")
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(470)
            .build();
        let body = gtk::Box::new(Vertical, 14);
        body.set_margin_start(22);
        body.set_margin_end(22);
        body.set_margin_top(20);
        body.set_margin_bottom(20);
        body.append(&label("CODEX   /   SIGN IN", "section"));
        let detail = gtk::Box::new(Vertical, 8);
        detail.set_margin_start(14);
        detail.set_margin_end(24);
        detail.set_margin_top(14);
        detail.set_margin_bottom(14);
        detail.append(&label("Continue with ChatGPT", "title"));
        let text = label(
            "Sign in through your default browser. Other Codex clients using this profile share the same sign-in.",
            "",
        );
        text.set_wrap(true);
        text.set_max_width_chars(42);
        detail.append(&text);
        let warning = label(
            "Save unsent work first. Changing accounts can close chats and discard drafts.",
            "minor",
        );
        warning.set_max_width_chars(43);
        warning.set_wrap(true);
        detail.append(&warning);
        let status = label("", "minor");
        status.set_max_width_chars(46);
        status.set_wrap(true);
        status.set_visible(false);
        detail.append(&status);
        body.append(&press::plate(&detail, &detail, Style::Panel));
        let (start, _) = key("OPEN BROWSER", Style::Primary, tx, || Action::Start);
        let (cancel, close) = key("CLOSE", Style::Key, tx, || Action::Close);
        let bar = gtk::Box::new(Horizontal, 8);
        let spacer = gtk::Box::new(Horizontal, 0);
        spacer.set_hexpand(true);
        bar.append(&cancel);
        bar.append(&spacer);
        bar.append(&start);
        body.append(&bar);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let sender = tx.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                emit(&sender, Event::SignIn(Action::Close));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let sender = tx.clone();
        window.connect_close_request(move |_| {
            emit(&sender, Event::SignIn(Action::Close));
            glib::Propagation::Stop
        });
        Self {
            button,
            window,
            start,
            close,
            status,
            flow: Flow::default(),
            tx: tx.clone(),
            launcher: None,
        }
    }

    pub fn account(&mut self, r: &Value) {
        if signed_out(r) {
            self.button.set_visible(true);
        } else {
            self.offline();
        }
    }

    fn stop_launcher(&mut self) {
        if let Some(task) = self.launcher.take() {
            task.cancel();
        }
    }
    pub fn offline(&mut self) {
        self.flow.reset();
        self.stop_launcher();
        self.window.set_visible(false);
        self.button.set_visible(false);
        self.render("", false);
    }
    fn render(&self, message: &str, error: bool) {
        self.status.set_text(message);
        self.status.set_visible(!message.is_empty());
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
        self.start.set_visible(matches!(self.flow.step, Step::Idle));
        self.close.set_text(
            if matches!(self.flow.step, Step::Starting | Step::Waiting(_)) {
                "CANCEL SIGN-IN"
            } else {
                "CLOSE"
            },
        );
    }
    fn expire(&self, seconds: u32) {
        let sender = self.tx.clone();
        let serial = self.flow.serial;
        glib::timeout_add_seconds_local_once(seconds, move || {
            emit(&sender, Event::SignIn(Action::Timeout(serial)))
        });
    }
    fn abort(&mut self, reason: &'static str) -> Option<Rpc> {
        self.stop_launcher();
        let rpc = self.flow.cancel(reason);
        if rpc.is_some() {
            self.expire(10);
        }
        if rpc.is_some() && reason.is_empty() {
            self.render("Waiting for Codex to cancel the previous sign-in…", false);
        } else {
            self.render(reason, !reason.is_empty());
        }
        rpc
    }
    pub fn action(&mut self, action: Action) -> Option<Rpc> {
        if !self.button.is_visible() {
            return None;
        }
        match action {
            Action::Open => {
                self.window.present();
                self.start.grab_focus();
            }
            Action::Start if self.window.is_visible() && matches!(self.flow.step, Step::Idle) => {
                let serial = self.flow.transition(Step::Starting);
                self.render("Requesting sign-in from Codex…", false);
                self.expire(20);
                return Some((
                    Request::Start(self.flow.session, serial),
                    "account/login/start",
                    json!({"type":"chatgpt"}),
                ));
            }
            Action::Close => {
                self.window.set_visible(false);
                if !matches!(self.flow.step, Step::Canceling) {
                    return self.abort("");
                }
            }
            Action::BrowserFailed(serial) if self.flow.serial == serial => {
                return self
                    .abort("Could not open your default browser. Check its settings and retry.");
            }
            Action::Timeout(serial) if self.flow.serial == serial => {
                if matches!(self.flow.step, Step::Canceling) {
                    self.flow.transition(Step::Idle);
                    self.render("Codex did not confirm cancellation. Close any old sign-in tabs before retrying.",true);
                } else {
                    return self.abort("Sign-in timed out. Close any old sign-in tabs and retry.");
                }
            }
            Action::Cleanup(session, id)
                if session == self.flow.session && !self.flow.matches(&id) =>
            {
                return Some(cancel_request(Request::Cleanup, &id));
            }
            _ => {}
        }
        None
    }

    pub fn response(&mut self, req: Request, v: &Value) {
        let result = &v["result"];
        match req {
            Request::Start(session, serial) => {
                if !self.flow.accepts(session, serial) {
                    if session == self.flow.session
                        && let Some(id) = login_id(result)
                    {
                        emit(&self.tx, Event::SignIn(Action::Cleanup(session, id.into())));
                    }
                    return;
                }
                let Some(id) = login_id(result) else {
                    self.flow.transition(Step::Idle);
                    self.render("Codex could not start sign-in. Check your connection or use codex login in a terminal.",true);
                    return;
                };
                self.flow.transition(Step::Waiting(id.into()));
                let Some(uri) = authorization_url(result).filter(|_| v["error"].is_null()) else {
                    self.flow.transition(Step::Idle);
                    self.render("Unexpected sign-in address. No browser was opened. Update Codex or try codex login in a terminal.",true);
                    emit(&self.tx, Event::SignIn(Action::Cleanup(session, id.into())));
                    return;
                };
                self.render("Finish signing in through your browser. This window will close when Codex confirms.",false);
                self.expire(300);
                let serial = self.flow.serial;
                let sender = self.tx.clone();
                let task = gio::Cancellable::new();
                gtk::UriLauncher::new(uri).launch(Some(&self.window), Some(&task), move |r| {
                    if r.is_err() {
                        emit(&sender, Event::SignIn(Action::BrowserFailed(serial)));
                    }
                });
                self.launcher = Some(task);
            }
            Request::Cancel(serial, reason) if self.flow.serial == serial => {
                self.flow.transition(Step::Idle);
                if v["error"].is_null()
                    && matches!(result["status"].as_str(), Some("canceled" | "notFound"))
                {
                    self.render(reason, !reason.is_empty());
                } else {
                    self.render("Codex did not confirm cancellation. Close any old sign-in tabs before retrying.",true);
                }
            }
            _ => {}
        }
    }
    pub fn completed(&mut self, p: &Value) -> bool {
        let Some(success) = self.flow.complete(p) else {
            return false;
        };
        self.stop_launcher();
        if success {
            self.window.set_visible(false);
            self.render("", false);
        } else {
            self.render(
                "Sign-in did not finish. Close the browser tab and try again.",
                true,
            );
        }
        success
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_signed_out_openai_profile_offers_login() {
        assert!(signed_out(
            &json!({"account":null,"requiresOpenaiAuth":true})
        ));
        assert!(signed_out(&json!({"requiresOpenaiAuth":true})));
        for profile in [
            json!({"account":null,"requiresOpenaiAuth":false}),
            json!({"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}),
            json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":true}),
            json!({"account":null}),
            Value::Null,
        ] {
            assert!(!signed_out(&profile));
        }
    }

    #[test]
    fn accepts_the_exact_official_endpoint_only() {
        let mut result = json!({"type":"chatgpt","loginId":"test","authUrl":"https://auth.openai.com/oauth/authorize?response_type=code&scope=openid%20email"});
        assert!(authorization_url(&result).is_some());
        assert_eq!(login_id(&result), Some("test"));
        result["type"] = json!("chatgptDeviceCode");
        assert!(authorization_url(&result).is_none());
        result["type"] = json!("chatgpt");
        for bad in [
            "http://auth.openai.com/oauth/authorize?a=b",
            "https://auth.openai.com.invalid/oauth/authorize?a=b",
            "https://auth.openai.com@site.invalid/oauth/authorize?a=b",
            "https://auth.openai.com:443/oauth/authorize?a=b",
            "https://auth.openai.com/oauth/authorize",
            "https://auth.openai.com/oauth/authorize?",
            "https://auth.openai.com/oauth/authorize/../another?a=b",
            "https://auth.openai.com/oauth/authorize?a=b#anchor",
            "https://auth.openai.com/oauth/authorize?a=b\n",
            "file:///oauth/authorize?a=b",
        ] {
            result["authUrl"] = json!(bad);
            assert!(authorization_url(&result).is_none());
        }
        for bad in ["", "\0", "id with spaces", "one\ntwo"] {
            result["loginId"] = json!(bad);
            assert_eq!(login_id(&result), None);
        }
    }

    #[test]
    fn waiting_only_accepts_the_matching_completion_once() {
        let mut flow = Flow::default();
        let reply = json!({"success":true,"loginId":"one"});
        flow.transition(Step::Waiting("one".into()));
        assert_eq!(
            flow.complete(&json!({"success":true,"loginId":"two"})),
            None
        );
        assert_eq!(flow.complete(&json!({"success":true})), None);
        assert_eq!(flow.complete(&reply), Some(true));
        assert_eq!(flow.complete(&reply), None);
        flow.transition(Step::Waiting("two".into()));
        assert_eq!(
            flow.complete(&json!({"loginId":"two","success":false,"error":"test"})),
            Some(false)
        );
        flow.transition(Step::Waiting("three".into()));
        flow.reset();
        assert_eq!(
            flow.complete(&json!({"loginId":"three","success":true})),
            None
        );
    }

    #[test]
    fn cancellation_and_disconnect_retire_only_the_current_operation() {
        let mut flow = Flow::default();
        let session = flow.session;
        let old = flow.transition(Step::Starting);
        assert!(flow.accepts(session, old));
        assert!(flow.cancel("").is_none());
        let next = flow.transition(Step::Starting);
        assert!(!flow.accepts(session, old));
        assert!(flow.accepts(session, next));
        let waiting = flow.transition(Step::Waiting("active".into()));
        assert!(!flow.accepts(session, next));
        let (_, method, args) = flow.cancel("timeout").unwrap();
        assert_eq!(method, "account/login/cancel");
        assert_eq!(args, json!({"loginId":"active"}));
        assert_ne!(flow.serial, waiting);
        assert_eq!(
            flow.complete(&json!({"loginId":"active","success":true})),
            None
        );
        flow.reset();
        let fresh = flow.transition(Step::Starting);
        assert!(!flow.accepts(session, fresh));
        assert!(flow.accepts(flow.session, fresh));
    }
}
