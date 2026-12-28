//! Thread eligibility is a write-only choice in the app-server API.
//! Profile readiness and the selected summary are independent of this
//! choice. A missing summary must never be treated as a switch position.
use crate::{
    Client, Event, Request as Rpc, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Allow,
    Exclude,
}
impl Mode {
    fn wire(self) -> &'static str {
        match self {
            Self::Allow => "enabled",
            Self::Exclude => "disabled",
        }
    }
    fn confirm(self) -> &'static str {
        match self {
            Self::Allow => {
                "Allow this chat to contribute to memory? Details from this chat may inform future work."
            }
            Self::Exclude => {
                "Exclude this chat from future memory updates? Existing and already loaded memories will remain."
            }
        }
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    Closed(u64),
    Refresh(u64),
    Reveal(u64),
    Ask(u64, Mode),
    Cancel(u64),
    Confirm(u64),
    Timeout(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Status,
    Read,
    Set(Mode),
}

impl Op {
    fn params(self, thread: &str) -> (&'static str, Value) {
        match self {
            Self::Status => ("memory/status", json!({})),
            Self::Read => ("thread/memory/read", json!({"threadId":thread})),
            Self::Set(mode) => (
                "thread/memoryMode/set",
                json!({"threadId":thread,"mode":mode.wire()}),
            ),
        }
    }
    fn failure(self) -> &'static str {
        match self {
            Self::Status => "Profile status unavailable",
            Self::Read => {
                "No summary available here. The server requires a started or resumed chat and support for memory summaries."
            }
            Self::Set(_) => {
                "Codex could not confirm the change. Check that the chat is saved and your server supports memory."
            }
        }
    }
    fn parse(self, reply: &Value) -> Option<String> {
        if !reply["error"].is_null() {
            return None;
        }
        let result = reply["result"].as_object()?;
        let text = match self {
            Self::Status => {
                let n = result.get("v2ConsolidatedThreads")?.as_u64()?;
                let ready = if result.get("v2Ready")?.as_bool()? { "ready" } else { "pending" };
                let chats = if n == 1 { "chat" } else { "chats" };
                format!("Memory v2 {ready}  ·  {n} consolidated {chats}")
            }
            Self::Read => match result.get("summary")? {
                Value::Null => {
                    "Codex returned no summary. Memory may be disabled or the summary may be unavailable.".into()
                }
                Value::String(s) if !s.trim().is_empty() => summary(s),
                _ => return None,
            },
            Self::Set(Mode::Allow) => "Codex accepted Allow for this chat.".into(),
            Self::Set(Mode::Exclude) => "Codex accepted Exclude for this chat.".into(),
        };
        Some(text)
    }
}

// Plain GTK text only. Never copy a summary into the draft, transcript,
// notification, clipboard or files unless the reader copies it themselves.
fn summary(s: &str) -> String {
    const LIMIT: usize = 64 * 1024;
    let end = s.char_indices().nth(LIMIT).map_or(s.len(), |(i, _)| i);
    let mut text = s[..end].replace('\0', "�");
    if end < s.len() {
        text.push_str("\n\n… Summary truncated.");
    }
    text
}

pub struct Request {
    serial: u64,
    op: Op,
}

#[derive(Default)]
pub struct State(Option<Dialog>);
impl State {
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

struct Dialog {
    thread: String,
    epoch: u64,
    generation: u64,
    pending: Option<(u64, Op)>,
    choice: Option<Mode>,
    window: gtk::Window,
    status: gtk::Label,
    refresh: gtk::Button,
    read: gtk::Button,
    hide: gtk::Button,
    summary: gtk::Label,
    scroll: gtk::ScrolledWindow,
    panel: gtk::Stack,
    note: gtk::Label,
    ask: gtk::Label,
    cancel: gtk::Button,
}
impl Drop for Dialog {
    fn drop(&mut self) {
        self.window.close();
    }
}

fn lines(text: &str, class: &str) -> gtk::Label {
    let l = ui::label(text, class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_hexpand(true);
    l
}
fn card() -> gtk::Box {
    let b = gtk::Box::new(V, 8);
    b.set_margin_start(15);
    b.set_margin_end(22);
    b.set_margin_top(10);
    b.set_margin_bottom(14);
    b
}
impl Dialog {
    fn new(c: &Client, thread: String, g: u64) -> Self {
        let window = gtk::Window::builder()
            .title("Chat memory")
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(588)
            .default_height(440)
            .build();
        let button = |title: &str, style: Style, action: Action| {
            let b = gtk::Button::new();
            press::key(&b, &ui::label(title, "action"), style);
            let tx = c.active.tx.clone();
            b.connect_clicked(move |_| emit(&tx, Event::Memory(action)));
            b
        };
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(31);
        let top = gtk::Box::new(H, 11);
        top.append(&ui::label("MEMORY   /   THIS CHAT", "section"));
        let title = ui::short(&c.ui.title.text());
        title.add_css_class("title");
        title.set_xalign(1.);
        top.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let tx = c.active.tx.clone();
        close.connect_clicked(move |_| emit(&tx, Event::Memory(Action::Closed(g))));
        top.append(&close);
        body.append(&top);

        let row = gtk::Box::new(H, 8);
        row.append(&ui::label("PROFILE", "section"));
        let status = ui::short("");
        status.add_css_class("minor");
        row.append(&status);
        let refresh = button("REFRESH", Style::Key, Action::Refresh(g));
        row.append(&refresh);
        body.append(&row);

        let panel = gtk::Stack::new();
        let options = card();
        let actions = gtk::Box::new(H, 8);
        let label = ui::label("MEMORY UPDATES", "section");
        label.set_hexpand(true);
        actions.append(&label);
        actions.append(&button("ALLOW…", Style::Key, Action::Ask(g, Mode::Allow)));
        actions.append(&button(
            "EXCLUDE…",
            Style::Key,
            Action::Ask(g, Mode::Exclude),
        ));
        options.append(&actions);
        options.append(&lines(
            "Choose whether this chat can contribute to Codex memory. Your profile settings still apply. The server does not report the current choice.",
            "minor",
        ));
        panel.add_named(&options, Some("options"));
        let confirm = card();
        let ask = lines("", "title");
        confirm.append(&ask);
        let controls = gtk::Box::new(H, 8);
        controls.set_halign(gtk::Align::End);
        controls.append(&button("CONFIRM", Style::Primary, Action::Confirm(g)));
        let cancel = button("CANCEL", Style::Key, Action::Cancel(g));
        controls.append(&cancel);
        confirm.append(&controls);
        panel.add_named(&confirm, Some("confirm"));
        body.append(&press::plate(&panel, &panel, Style::Panel));
        let note = lines("", "section");
        note.set_visible(false);
        body.append(&note);

        let details = card();
        let row = gtk::Box::new(H, 8);
        let label = ui::label("SELECTED SUMMARY", "section");
        label.set_hexpand(true);
        row.append(&label);
        let read = button("SHOW", Style::Key, Action::Reveal(g));
        let hide = button("HIDE", Style::Key, Action::Reveal(g));
        hide.set_visible(false);
        row.append(&read);
        row.append(&hide);
        details.append(&row);
        let summary = lines("", "minor");
        summary.set_valign(gtk::Align::Start);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&summary)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(68)
            .build();
        details.append(&scroll);
        let summary_panel = press::plate(&details, &details, Style::Panel);
        summary_panel.set_vexpand(true);
        body.append(&summary_panel);

        let tx = c.active.tx.clone();
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                emit(&tx, Event::Memory(Action::Cancel(g)));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(key);
        let tx = c.active.tx.clone();
        window.connect_hide(move |_| emit(&tx, Event::Memory(Action::Closed(g))));
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        close.grab_focus();
        window.present();
        let dlg = Self {
            thread,
            epoch: c.tasks.navigation,
            generation: g,
            pending: None,
            choice: None,
            window,
            status,
            refresh,
            read,
            hide,
            summary,
            scroll,
            panel,
            note,
            ask,
            cancel,
        };
        dlg.conceal();
        dlg
    }
    fn conceal(&self) {
        self.summary.set_selectable(false);
        self.read.set_visible(true);
        if self.hide.has_focus() && self.read.is_sensitive() {
            self.read.grab_focus();
        }
        self.hide.set_visible(false);
        self.summary.set_text(
            "Show the memory summary selected by Codex for this session. It may contain private details from other chats.",
        );
        self.scroll.vadjustment().set_value(0.);
    }
    fn set_busy(&self, busy: bool) {
        self.panel.set_sensitive(!busy);
        self.read.set_sensitive(!busy);
        self.refresh.set_sensitive(!busy);
    }
    fn notice(&self, n: &str, err: bool) {
        self.note.set_visible(!n.is_empty());
        self.note.set_text(n);
        if err {
            self.note.add_css_class("error");
        } else {
            self.note.remove_css_class("error");
        }
    }
    fn finish(&mut self, serial: u64, op: Op, reply: &Value) {
        if self.pending != Some((serial, op)) {
            return;
        }
        self.pending = None;
        self.set_busy(false);
        let text = op.parse(reply);
        let message = text.as_deref().unwrap_or_else(|| op.failure());
        match op {
            Op::Read => {
                self.summary.set_text(message);
                self.scroll.vadjustment().set_value(0.);
                self.hide.set_visible(true);
                self.hide.grab_focus();
                self.read.set_visible(false);
                self.summary.set_selectable(text.is_some());
            }
            Op::Status => self.status.set_text(message),
            Op::Set(_) => self.notice(message, text.is_none()),
        };
    }
}

impl Client {
    pub fn memory_open(&mut self) {
        if !self.foreground || self.web.active {
            return;
        }
        if !self.ready {
            self.ui
                .message("Codex is offline. Reconnect with Ctrl+Shift+L.", true);
            return;
        }
        let Some(thread) = self.active.id.clone().filter(|s| !s.is_empty()) else {
            self.ui.message(
                "Start a Codex chat before opening its memory settings.",
                false,
            );
            return;
        };
        if let Some(s) = self.memory_dialog() {
            s.window.present();
            return;
        }
        self.active.memory.0 = Some(Dialog::new(self, thread, self.serial + 1));
        self.memory_send(Op::Status);
    }
    fn memory_dialog(&mut self) -> Option<&mut Dialog> {
        let d = self.active.memory.0.as_ref()?;
        if !self.foreground
            || self.web.active
            || !self.ready
            || d.epoch != self.tasks.navigation
            || self.active.id.as_ref() != Some(&d.thread)
            || !d.window.is_visible()
        {
            self.active.memory.reset();
            return None;
        }
        self.active.memory.0.as_mut()
    }
    fn memory_send(&mut self, op: Op) {
        let serial = self.serial + 1;
        let tx = self.active.tx.clone();
        let Some(d) = self.memory_dialog() else {
            return;
        };
        if d.pending.is_some() {
            return;
        }
        let (method, args) = op.params(&d.thread);
        d.pending = Some((serial, op));
        d.set_busy(true);
        match op {
            Op::Read => d.summary.set_text("Reading summary…"),
            Op::Status => d.status.set_text("Reading profile status…"),
            Op::Set(_) => {
                d.conceal();
                d.notice("Waiting for Codex…", false);
            }
        }
        self.request(Rpc::Memory(Request { serial, op }), method, args);
        glib::timeout_add_seconds_local_once(12, move || {
            emit(&tx, Event::Memory(Action::Timeout(serial)))
        });
    }
    pub fn memory_action(&mut self, a: Action) {
        if matches!(a, Action::Open) {
            return self.memory_open();
        }
        let Some(d) = self.memory_dialog() else {
            return;
        };
        let g = d.generation;
        match a {
            Action::Closed(id) if id == g => self.active.memory.reset(),
            Action::Timeout(serial) => {
                if let Some((_, op)) = d.pending {
                    d.finish(serial, op, &Value::Null);
                }
            }
            Action::Cancel(id) if id == g => {
                if d.choice.take().is_some() {
                    d.panel.set_visible_child_name("options");
                    d.refresh.set_sensitive(true);
                    d.read.set_sensitive(true);
                } else {
                    self.active.memory.reset();
                }
            }
            _ if d.pending.is_some() => (),
            Action::Refresh(id) if id == g && d.choice.is_none() => self.memory_send(Op::Status),
            Action::Reveal(id) if id == g => {
                if d.hide.is_visible() {
                    d.conceal();
                } else if d.choice.is_none() {
                    self.memory_send(Op::Read);
                }
            }
            Action::Ask(id, mode) if id == g && d.choice.is_none() => {
                d.choice = Some(mode);
                d.ask.set_text(mode.confirm());
                d.panel.set_visible_child_name("confirm");
                d.refresh.set_sensitive(false);
                d.read.set_sensitive(false);
                d.cancel.grab_focus();
            }
            Action::Confirm(id) if id == g => {
                if let Some(mode) = d.choice.take() {
                    d.panel.set_visible_child_name("options");
                    self.memory_send(Op::Set(mode));
                }
            }
            _ => (),
        }
    }
    pub fn memory_reply(&mut self, req: Request, reply: &Value) {
        if let Some(d) = self.memory_dialog() {
            d.finish(req.serial, req.op, reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_commands_have_separate_scope() {
        assert_eq!(Op::Status.params("chat"), ("memory/status", json!({})));
        assert_eq!(
            Op::Read.params("chat"),
            ("thread/memory/read", json!({"threadId":"chat"}))
        );
        for (m, wire) in [(Mode::Allow, "enabled"), (Mode::Exclude, "disabled")] {
            assert_eq!(
                Op::Set(m).params("example"),
                (
                    "thread/memoryMode/set",
                    json!({"threadId":"example","mode":wire})
                )
            );
        }
    }

    #[test]
    fn server_readiness_does_not_infer_a_chat_setting() {
        let reply = json!({"result":{"v2Ready":true,"v2ConsolidatedThreads":0}});
        assert_eq!(
            Op::Status.parse(&reply).as_deref(),
            Some("Memory v2 ready  ·  0 consolidated chats")
        );
        assert!(Op::Read.parse(&reply).is_none());
        let reply = json!({"result":{"summary":null}});
        assert!(Op::Read.parse(&reply).unwrap().contains("no summary"));
        assert!(Op::Status.parse(&reply).is_none());
    }

    #[test]
    fn backend_errors_and_malformed_replies_do_not_leak() {
        for op in [Op::Status, Op::Read, Op::Set(Mode::Exclude)] {
            for reply in [
                json!({"error":{"message":"private path"},"result":{}}),
                Value::Null,
                json!({"result":false}),
            ] {
                assert!(op.parse(&reply).is_none());
            }
        }
        let reply = json!({"result":{}});
        assert!(
            Op::Set(Mode::Allow)
                .parse(&reply)
                .unwrap()
                .contains("accepted")
        );
    }

    #[test]
    fn summary_keeps_unicode_and_bounds_work() {
        let reply = json!({"result":{"summary":"<b>testing</b>\0\n🎨"}});
        assert_eq!(Op::Read.parse(&reply).unwrap(), "<b>testing</b>�\n🎨");
        assert!(summary(&"ł".repeat(65537)).ends_with("… Summary truncated."));
    }
}
