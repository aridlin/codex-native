//! The server queue belongs to the thread, independently of this app's
//! follow-ups. Even resuming the thread can run pending work. Only query or
//! change the queue here, never attach to a thread or submit a new message.
use super::{Action as Flow, Client, Event, Request as Rpc, Sender, Style, emit, press, ui};
use crate::icons;
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};

const LIMIT: usize = 64;
const MAX_TEXT: usize = 256 * 1024;
const STALE: &str = "The queue changed. Check the latest messages before making changes.";

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    Close(u64),
    Refresh(u64),
    Timeout(u64),
    Move(u64, usize, usize),
    Inspect(u64, usize, bool),
    Cancel(u64),
    Apply(u64),
}

pub struct Request(u64);
#[derive(Default)]
pub struct State(Option<Dialog>);
impl State {
    pub fn close(&self) {
        if let Some(d) = &self.0
            && d.window.is_visible()
        {
            d.window.close();
        }
    }
}

fn send(tx: &Sender, a: Action) {
    emit(tx, Event::Flow(Flow::Server(a)));
}

// Preserve the whole server snapshot, including opaque metadata. Indexes
// belong to a single revision. The backend accepts edits by ID without a
// revision, so re-read the complete list immediately before every change.
#[derive(Default, PartialEq)]
struct Snapshot {
    rows: Vec<Value>,
    more: bool,
}
impl Snapshot {
    fn parse(reply: &Value) -> Option<Self> {
        let data = &reply["result"];
        let rows = data["data"].as_array()?;
        if !reply["error"].is_null() || rows.len() > LIMIT {
            return None;
        }
        let mut ids = std::collections::HashSet::new();
        for row in rows {
            let id = row["id"].as_str()?;
            if !crate::inbox::valid_id(id)
                || !ids.insert(id)
                || row["input"].as_array()?.is_empty()
                || !row["clientUserMessageId"].is_string()
            {
                return None;
            }
        }
        let more = match &data["nextCursor"] {
            Value::Null => false,
            Value::String(s) if !s.is_empty() => true,
            _ => return None,
        };
        Some(Self {
            rows: rows.clone(),
            more,
        })
    }

    fn change(&self, thread: &str, change: &Change) -> Option<(&'static str, Value)> {
        if self.more {
            return None;
        }
        match change {
            Change::Move(a, b) => {
                if a.abs_diff(*b) != 1 || *a >= self.rows.len() || *b >= self.rows.len() {
                    return None;
                }
                let mut ids: Vec<_> = self.rows.iter().map(|r| &r["id"]).collect();
                ids.swap(*a, *b);
                Some((
                    "thread/queue/reorder",
                    json!({"threadId":thread,"queuedSubmissionIds":ids}),
                ))
            }
            Change::Text(index, text) => {
                let row = self.rows.get(*index)?;
                let original = plain(row)?;
                let mut args = json!({"threadId":thread,"queuedSubmissionId":row["id"]});
                if let Some(text) = text {
                    if !valid_edit(text) || text == original {
                        return None;
                    }
                    // Omitting responsesapiClientMetadata preserves it.
                    args["input"] = row["input"].clone();
                    args["input"][0]["text"] = json!(text);
                    Some(("thread/queue/update", args))
                } else {
                    Some(("thread/queue/delete", args))
                }
            }
        }
    }
}

// Editing a rich input as plain text would silently drop attachment spans,
// skills, images or future fields. Never expose a raw data URL in the GUI.
fn plain(row: &Value) -> Option<&str> {
    let [item] = row["input"].as_array()?.as_slice() else {
        return None;
    };
    let text = item["text"].as_str()?;
    (item["type"] == "text"
        && item
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "type" | "text" | "text_elements"))
        && item
            .get("text_elements")
            .is_none_or(|a| a.as_array().is_some_and(Vec::is_empty))
        && text.len() <= MAX_TEXT
        && !text.contains('\0')
        && !text.trim().is_empty())
    .then_some(text)
}

fn valid_edit(text: &str) -> bool {
    !text.trim().is_empty()
        && !text.contains('\0')
        && text.len() <= MAX_TEXT
        && crate::commands::parse(text).is_none()
}

enum Change {
    Move(usize, usize),
    Text(usize, Option<String>),
}
impl Change {
    fn accepted(&self, rows: &Snapshot, reply: &Value) -> bool {
        let result = &reply["result"];
        if !reply["error"].is_null() || !result.is_object() {
            return false;
        }
        match self {
            Self::Move(..) => true,
            Self::Text(_, None) => result["deleted"] == true,
            Self::Text(index, Some(text)) => {
                let Some(row) = rows.rows.get(*index) else {
                    return false;
                };
                let updated = &result["queuedSubmission"];
                updated["id"] == row["id"]
                    && updated["clientUserMessageId"] == row["clientUserMessageId"]
                    && plain(updated) == Some(text.as_str())
            }
        }
    }
}
enum Step {
    List,
    Verify(Change),
    Write(Change),
}

struct Editor {
    pos: usize,
    remove: bool,
    text: gtk::TextView,
    apply: gtk::Button,
}
struct Dialog {
    thread: String,
    generation: u64,
    login: u64,
    tx: Sender,
    window: gtk::Window,
    refresh: gtk::Button,
    heading: gtk::Label,
    area: gtk::Box,
    note: gtk::Label,
    snapshot: Snapshot,
    revision: u64,
    editor: Option<Editor>,
    pending: Option<(u64, Step)>,
    dirty: bool,
}
impl Drop for Dialog {
    fn drop(&mut self) {
        if self.window.is_visible() {
            self.window.close();
        }
    }
}

fn key(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}
fn bind(tx: &Sender, button: &gtk::Button, action: Action) {
    let tx = tx.clone();
    button.connect_clicked(move |_| send(&tx, action));
}
fn copy(text: &str) -> gtk::Button {
    let b = icons::button("edit-copy-symbolic");
    b.set_tooltip_text(Some("Copy message"));
    let text = text.to_owned();
    b.connect_clicked(move |b| b.clipboard().set_text(&text));
    b
}

impl Dialog {
    fn new(c: &Client, thread: String, g: u64) -> Self {
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Server queue")
            .default_width(640)
            .default_height(410)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(20);
        body.set_margin_end(22);
        body.set_margin_top(16);
        body.set_margin_bottom(37);
        let header = gtk::Box::new(H, 10);
        header.append(&ui::label("SERVER QUEUE", "section"));
        let heading = ui::short("Reading…");
        heading.add_css_class("title");
        header.append(&heading);
        let refresh = icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh server queue"));
        bind(&c.active.tx, &refresh, Action::Refresh(g));
        header.append(&refresh);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close()
            }
        });
        header.append(&close);
        body.append(&header);
        let area = gtk::Box::new(V, 8);
        area.set_vexpand(true);
        body.append(&area);
        let note = ui::label("", "minor");
        note.set_wrap(true);
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let tx = c.active.tx.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                send(&tx, Action::Cancel(g));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let tx = c.active.tx.clone();
        window.connect_close_request(move |_| {
            send(&tx, Action::Close(g));
            glib::Propagation::Proceed
        });
        window.present();
        Self {
            thread,
            generation: g,
            login: c.login,
            tx: c.active.tx.clone(),
            window,
            refresh,
            heading,
            area,
            note,
            snapshot: Snapshot::default(),
            revision: 0,
            editor: None,
            pending: None,
            dirty: false,
        }
    }

    fn current(&self, c: &Client) -> bool {
        c.foreground
            && c.ready
            && c.server.connected()
            && !c.web.active
            && c.active.id.as_ref() == Some(&self.thread)
            && self.login == c.login
            && self.window.is_visible()
    }

    fn clear(&self) {
        while let Some(w) = self.area.first_child() {
            self.area.remove(&w);
        }
    }

    fn stale(&mut self, message: &str) {
        self.dirty = true;
        self.note.set_text(message);
        self.note.add_css_class("error");
        if let Some(e) = &self.editor {
            e.apply.set_sensitive(false);
            e.text.set_editable(false);
        } else {
            self.area.set_sensitive(false);
        }
    }

    fn render(&mut self, snapshot: Snapshot, revision: u64) {
        self.clear();
        self.revision = revision;
        self.snapshot = snapshot;
        let count = self.snapshot.rows.len();
        self.heading.set_text(&format!("{count} pending"));
        let rows = gtk::Box::new(V, 6);
        if count == 0 {
            let empty = ui::label("No messages waiting on the server.", "title");
            empty.set_vexpand(true);
            empty.set_halign(gtk::Align::Center);
            rows.append(&empty);
        }
        let mut restricted = self.snapshot.more;
        for (i, item) in self.snapshot.rows.iter().enumerate() {
            let row = gtk::Box::new(H, 6);
            let line = gtk::Box::new(H, 9);
            line.set_margin_start(12);
            line.set_margin_end(16);
            line.set_margin_top(10);
            line.set_margin_bottom(10);
            line.append(&ui::label(&format!("{:02}", i + 1), "section"));
            let text = plain(item);
            let summary = text
                .and_then(|s| s.trim().lines().next())
                .unwrap_or("Rich or large message");
            let title = ui::short(&summary.chars().take(180).collect::<String>());
            title.add_css_class("title");
            line.append(&title);
            let pick = gtk::Button::new();
            press::key(&pick, &line, Style::Field);
            pick.set_hexpand(true);
            let editable = text.is_some() && !self.snapshot.more;
            restricted |= !editable;
            pick.set_sensitive(editable);
            pick.set_tooltip_text(Some(if editable {
                "View or edit queued text"
            } else {
                "Only plain text messages can be edited"
            }));
            bind(&self.tx, &pick, Action::Inspect(revision, i, false));
            row.append(&pick);
            if let Some(s) = text {
                row.append(&copy(s));
            }
            for (name, tip, enabled, action) in [
                (
                    "go-up-symbolic",
                    "Move earlier",
                    i > 0,
                    Action::Move(revision, i, i.saturating_sub(1)),
                ),
                (
                    "go-down-symbolic",
                    "Move later",
                    i + 1 < count,
                    Action::Move(revision, i, i + 1),
                ),
                (
                    "document-edit-symbolic",
                    "View or edit text",
                    editable,
                    Action::Inspect(revision, i, false),
                ),
                (
                    "user-trash-symbolic",
                    "Remove message…",
                    editable,
                    Action::Inspect(revision, i, true),
                ),
            ] {
                let b = icons::button(name);
                b.set_valign(gtk::Align::Center);
                b.set_tooltip_text(Some(tip));
                b.set_sensitive(enabled && !self.snapshot.more);
                if !b.is_sensitive() {
                    b.set_opacity(0.42);
                }
                bind(&self.tx, &b, action);
                row.append(&b);
            }
            rows.append(&row);
        }
        self.area.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&rows)
                .build(),
        );
        self.note.remove_css_class("error");
        self.note.set_text(if self.snapshot.more {
            "Only the first page is shown. Changes are disabled for partial queues."
        } else if restricted {
            "Rich or large messages can be reordered. Edit and remove are for plain text only."
        } else {
            "Separate from this window’s queue. Codex may run pending messages automatically."
        });
    }

    fn inspect(&mut self, pos: usize, remove: bool) {
        let Some(original) = self.snapshot.rows.get(pos).and_then(plain) else {
            return;
        };
        self.clear();
        self.refresh.set_sensitive(false);
        self.refresh.set_opacity(0.42);
        self.heading.set_text(if remove {
            "Remove this message?"
        } else {
            "Edit queued message"
        });
        let text = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .vexpand(true)
            .editable(!remove)
            .left_margin(10)
            .right_margin(10)
            .top_margin(10)
            .bottom_margin(10)
            .build();
        text.add_css_class("prompt");
        text.buffer().set_text(original);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&text)
            .build();
        let field = press::plate(&scroll, &text, Style::Field);
        field.set_vexpand(true);
        self.area.append(&field);
        let footer = gtk::Box::new(H, 8);
        let duplicate = icons::button("edit-copy-symbolic");
        duplicate.set_tooltip_text(Some("Copy displayed text"));
        let view = text.clone();
        duplicate.connect_clicked(move |b| b.clipboard().set_text(&ui::content(&view)));
        footer.append(&duplicate);
        footer.append(&ui::short(&format!("Message {:02}", pos + 1)));
        let cancel = key("CANCEL", Style::Key);
        bind(&self.tx, &cancel, Action::Cancel(self.generation));
        footer.append(&cancel);
        let apply = if remove {
            key("REMOVE", Style::Danger)
        } else {
            key("SAVE", Style::Primary)
        };
        bind(&self.tx, &apply, Action::Apply(self.revision));
        footer.append(&apply);
        self.area.append(&footer);
        self.note.set_text(if remove {
            "This removes the message from the server queue for everyone using this chat."
        } else {
            "This changes the queued text on the server. Codex may run it automatically."
        });
        if remove {
            cancel.grab_focus();
        } else {
            apply.set_sensitive(false);
            let button = apply.downgrade();
            let original = original.to_owned();
            let view = text.downgrade();
            text.buffer().connect_changed(move |buffer| {
                if let Some(b) = button.upgrade()
                    && view.upgrade().is_some_and(|v| v.is_editable())
                {
                    let s = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                    b.set_sensitive(valid_edit(&s) && s.as_str() != original);
                }
            });
            text.grab_focus();
        }
        self.editor = Some(Editor {
            pos,
            remove,
            text,
            apply,
        });
    }
}

impl Client {
    pub fn server_queue_sync(&self) {
        let state = &self.active.flow.server_queue;
        if state.0.as_ref().is_some_and(|d| !d.current(self)) {
            state.close();
        }
    }

    fn server_queue_dialog(&mut self) -> Option<&mut Dialog> {
        if !self.active.flow.server_queue.0.as_ref()?.current(self) {
            self.active.flow.server_queue.0 = None;
            return None;
        }
        self.active.flow.server_queue.0.as_mut()
    }

    fn server_queue_request(&mut self, step: Step) {
        let serial = self.serial + 1;
        let Some(d) = self.server_queue_dialog() else {
            return;
        };
        if d.pending.is_some() {
            return;
        }
        let (method, params) = match &step {
            Step::List | Step::Verify(_) => (
                "thread/queue/list",
                json!({"threadId":d.thread,"limit":LIMIT}),
            ),
            Step::Write(change) => {
                let Some(op) = d.snapshot.change(&d.thread, change) else {
                    d.stale("Check this message before making changes.");
                    return;
                };
                op
            }
        };
        let tx = d.tx.clone();
        d.area.set_sensitive(false);
        d.refresh.set_sensitive(false);
        d.note.remove_css_class("error");
        d.note.set_text(match &step {
            Step::List => "Reading the server queue…",
            Step::Verify(_) => "Checking the latest messages…",
            Step::Write(_) => "Waiting for Codex to confirm the change…",
        });
        d.pending = Some((serial, step));
        d.dirty = false;
        self.request(Rpc::ServerQueue(Request(serial)), method, params);
        glib::timeout_add_seconds_local_once(12, move || send(&tx, Action::Timeout(serial)));
    }

    pub fn server_queue_action(&mut self, a: Action) {
        if matches!(a, Action::Open) {
            if !self.foreground || self.web.active {
                return;
            }
            if let Some(d) = self.server_queue_dialog() {
                d.window.present();
                return;
            }
            if !self.ready || !self.server.connected() {
                self.ui
                    .message("Reconnect to Codex to inspect this queue.", true);
                return;
            }
            let Some(thread) = self.active.id.clone().filter(|s| crate::inbox::valid_id(s)) else {
                self.ui
                    .message("Open a saved Codex chat to see its server queue.", false);
                return;
            };
            self.serial += 1;
            self.active.flow.server_queue.0 = Some(Dialog::new(self, thread, self.serial));
            self.server_queue_request(Step::List);
            return;
        }
        let Some(d) = self.server_queue_dialog() else {
            return;
        };
        match a {
            Action::Close(g) if g == d.generation => self.active.flow.server_queue.0 = None,
            Action::Timeout(serial) if d.pending.as_ref().is_some_and(|(id, _)| *id == serial) => {
                self.pending.remove(&serial);
                self.tasks.requests.remove(&serial);
                self.server_queue_reply(Request(serial), &Value::Null);
            }
            _ if d.pending.is_some() => (),
            Action::Cancel(g) if g == d.generation => {
                if d.editor.take().is_some() {
                    d.clear();
                    self.server_queue_request(Step::List);
                } else {
                    self.active.flow.server_queue.0 = None;
                }
            }
            Action::Refresh(g) if g == d.generation && d.editor.is_none() => {
                self.server_queue_request(Step::List)
            }
            _ if d.dirty || d.snapshot.more => (),
            Action::Apply(r) if r == d.revision => {
                if let Some(e) = &d.editor
                    && e.apply.is_sensitive()
                {
                    let change = Change::Text(e.pos, (!e.remove).then(|| ui::content(&e.text)));
                    self.server_queue_request(Step::Verify(change));
                }
            }
            _ if d.editor.is_some() => (),
            Action::Inspect(r, index, remove) if r == d.revision => d.inspect(index, remove),
            Action::Move(r, a, b) if r == d.revision => {
                self.server_queue_request(Step::Verify(Change::Move(a, b)))
            }
            _ => (),
        }
    }

    pub fn server_queue_changed(&mut self, p: &Value) {
        let Some(d) = self.server_queue_dialog() else {
            return;
        };
        if p["threadId"] != d.thread {
            return;
        }
        if d.pending.is_some() {
            d.dirty = true;
        } else if d.editor.is_some() {
            // Keep the unsaved edit available to copy, never apply it to a
            // different revision or replace it with an incoming message.
            d.stale("Queue changed. Copy any edits before cancelling to refresh.");
        } else {
            self.server_queue_request(Step::List);
        }
    }

    pub fn server_queue_reply(&mut self, Request(serial): Request, v: &Value) {
        let Some(d) = self.server_queue_dialog() else {
            return;
        };
        let Some((_, step)) = d.pending.take_if(|(id, _)| *id == serial) else {
            return;
        };
        d.area.set_sensitive(true);
        d.refresh.set_sensitive(d.editor.is_none());
        d.refresh
            .set_opacity(if d.editor.is_none() { 1.0 } else { 0.42 });
        match step {
            Step::List if d.dirty => self.server_queue_request(Step::List),
            Step::List => {
                if let Some(snapshot) = Snapshot::parse(v) {
                    d.render(snapshot, serial);
                } else {
                    d.clear();
                    d.heading.set_text("Unavailable");
                    d.stale("Could not read the queue. Refresh or check your Codex version.");
                }
            }
            Step::Verify(change) => {
                if d.dirty || Snapshot::parse(v).as_ref() != Some(&d.snapshot) {
                    if d.editor.is_some() {
                        d.stale("Could not verify the queue. Copy any edits before cancelling to refresh.");
                    } else {
                        d.stale(STALE);
                    }
                } else {
                    self.server_queue_request(Step::Write(change));
                }
            }
            Step::Write(change) => {
                if change.accepted(&d.snapshot, v) {
                    d.editor = None;
                    d.clear();
                    self.server_queue_request(Step::List);
                } else if d.editor.is_some() {
                    d.stale("Change unconfirmed. Copy any edits before cancelling to refresh.");
                } else {
                    d.stale("Change unconfirmed. Refresh to check the latest order.");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str) -> Value {
        json!({"id":id, "clientUserMessageId":"repeat", "responsesapiClientMetadata":{"test":"original"},
               "input":[{"type":"text","text":"  First line\nSecond line  ","text_elements":[]}]})
    }
    fn parse(rows: Value) -> Option<Snapshot> {
        Snapshot::parse(&json!({"result":{"data":rows}}))
    }
    #[test]
    fn reorder_uses_all_submission_ids_never_client_ids() {
        let mut s = parse(json!([row("a"), row("b"), row("c")])).unwrap();
        let change = Change::Move(0, 1);
        assert_eq!(
            s.change("t", &change),
            Some((
                "thread/queue/reorder",
                json!({"threadId":"t","queuedSubmissionIds":["b","a","c"]})
            ))
        );
        assert!(s.change("t", &Change::Move(2, 3)).is_none());
        s.more = true;
        assert!(s.change("t", &change).is_none());
        assert!(parse(json!([row("a"), row("a")])).is_none());
    }
    #[test]
    fn editing_preserves_text_and_omits_metadata() {
        let a = row("a");
        let s = parse(json!([a])).unwrap();
        let change = Change::Text(0, Some("  Żółty\n".into()));
        let (method, args) = s.change("t", &change).unwrap();
        assert_eq!(method, "thread/queue/update");
        assert_eq!(
            args,
            json!({"threadId":"t","queuedSubmissionId":"a","input":[{"type":"text","text":"  Żółty\n","text_elements":[]}]})
        );
        let mut updated = a;
        updated["input"] = args["input"].clone();
        assert!(change.accepted(&s, &json!({"result":{"queuedSubmission":updated}})));
        updated["id"] = json!("b");
        assert!(!change.accepted(&s, &json!({"result":{"queuedSubmission":updated}})));
        let delete = Change::Text(0, None);
        assert_eq!(
            s.change("t", &delete),
            Some((
                "thread/queue/delete",
                json!({"threadId":"t","queuedSubmissionId":"a"})
            ))
        );
        assert!(!delete.accepted(&s, &json!({"result":{"deleted":false}})));
    }
    #[test]
    fn no_partial_text_edits_or_removals() {
        let original = row("a");
        let mut changed = original.clone();
        changed["responsesapiClientMetadata"]["test"] = json!("different");
        assert!(parse(json!([original])) != parse(json!([changed])));
        for input in [
            json!([{"type":"text","text":"a","extra":true}]),
            json!([{"type":"text","text":"a","text_elements":[{}]}]),
            json!([{"type":"text","text":"one"},{"type":"image","url":"other"}]),
            json!([{"type":"text","text":"abc\u{0}def"}]),
        ] {
            let mut item = original.clone();
            item["input"] = input;
            let s = parse(json!([item])).unwrap();
            assert!(s.change("t", &Change::Text(0, None)).is_none());
            assert!(
                s.change("t", &Change::Text(0, Some("edit".into())))
                    .is_none()
            );
        }
    }
}
