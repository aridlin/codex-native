//! Follow-ups belong to their original thread. The server immediately drains its
//! own queue even after failures, before the client can apply usage limits.
//! Keep these jobs in this window. Start via the normal checked turn/start
//! path or explicitly steer one job into the current local turn.
mod manager;
mod phone;
mod resume;
mod saved;
pub mod server_queue;
use crate::{
    Client, Event, Phase, Request, Sender, commands, emit,
    press::{self, Style},
    server,
    ui::{self, content},
};
use gtk::{Orientation::Horizontal, glib, prelude::*};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, os::unix::fs::MetadataExt, path::Path, rc::Rc};

pub enum Action {
    Open,
    Server(server_queue::Action),
    Manage(u64, manager::Intent),
    Steer,
    Queue,
    Previous,
    Next,
    Earlier,
    Later,
    Edit,
    Edited(u64, Option<String>, bool),
    Remove,
    Start,
    SteerQueued(u64, String),
    SteeringExpired(u64),
}

pub struct Controls {
    pub strip: gtk::Box,
    pub selectors: gtk::Box,
    pub buttons: gtk::Box,
    steer: gtk::Button,
    counter: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    earlier: gtk::Button,
    later: gtk::Button,
    preview: gtk::Button,
    summary: gtk::Label,
    start: gtk::Button,
    now: gtk::Button,
    target: Rc<RefCell<Option<(u64, String)>>>,
}
fn button(tx: &Sender, b: gtk::Button, tip: &str, action: fn() -> Action) -> gtk::Button {
    b.set_tooltip_text(Some(tip));
    let tx = tx.clone();
    b.connect_clicked(move |_| emit(&tx, Event::Flow(action())));
    b
}
impl Controls {
    pub fn new(tx: &Sender) -> Self {
        let buttons = gtk::Box::new(Horizontal, 6);
        let steer = button(
            tx,
            gtk::Button::new(),
            "Adjust the current turn · Enter",
            || Action::Steer,
        );
        press::key(&steer, &ui::label("STEER", "action"), Style::FollowUp);
        buttons.append(&steer);
        let queue = button(
            tx,
            gtk::Button::new(),
            "Send after a successful turn · Ctrl+Enter\nPending messages stay in this window.",
            || Action::Queue,
        );
        press::key(&queue, &ui::label("QUEUE", "action"), Style::FollowUp);
        buttons.append(&queue);
        let strip = gtk::Box::new(Horizontal, 3);
        strip.add_css_class("reviews");
        let counter = ui::label("", "section");
        counter.set_tooltip_text(Some("Manage the queue  ·  Ctrl+Shift+Q"));
        counter.set_cursor_from_name(Some("pointer"));
        let open = gtk::GestureClick::new();
        open.set_button(1);
        let t = tx.clone();
        open.connect_released(move |_, _, _, _| emit(&t, Event::Flow(Action::Open)));
        counter.add_controller(open);
        strip.append(&counter);
        let icon = |name, hint, act| button(tx, crate::icons::button(name), hint, act);
        let previous = icon(
            "go-previous-symbolic",
            "Previous queued message",
            (|| Action::Previous) as fn() -> Action,
        );
        let next = icon("go-next-symbolic", "Next queued message", || Action::Next);
        let preview = button(
            tx,
            gtk::Button::new(),
            "View or edit queued message",
            || Action::Edit,
        );
        let line = gtk::Box::new(Horizontal, 6);
        line.append(&crate::icons::icon("document-edit-symbolic"));
        let summary = ui::short("");
        line.append(&summary);
        preview.set_child(Some(&line));
        preview.set_hexpand(true);
        let earlier = icon("go-up-symbolic", "Move earlier", || Action::Earlier);
        let later = icon("go-down-symbolic", "Move later", || Action::Later);
        let remove = icon("user-trash-symbolic", "Remove from queue", || {
            Action::Remove
        });
        let start = button(
            tx,
            gtk::Button::with_label("START"),
            "Start this message, then continue the queue",
            || Action::Start,
        );
        start.add_css_class("section");
        // A click can be delivered after a turn finishes or a different
        // queued message becomes selected. Bind both identities at click.
        let target = Rc::new(RefCell::new(None));
        let current = target.clone();
        let sender = tx.clone();
        let now = gtk::Button::with_label("STEER NOW");
        now.add_css_class("section");
        now.set_tooltip_text(Some(
            "Send only this queued message into the current turn. Keep the composer draft.",
        ));
        now.set_focus_on_click(false);
        now.connect_clicked(move |_| {
            if let Some((id, turn)) = current.take() {
                emit(&sender, Event::Flow(Action::SteerQueued(id, turn)));
            }
        });
        for b in [
            &previous, &next, &preview, &earlier, &later, &remove, &start, &now,
        ] {
            strip.append(b);
        }
        strip.set_visible(false);
        buttons.set_visible(false);
        Self {
            strip,
            selectors: gtk::Box::new(Horizontal, 6),
            buttons,
            steer,
            counter,
            previous,
            next,
            earlier,
            later,
            preview,
            summary,
            start,
            now,
            target,
        }
    }
}

// A long-running turn may outlive the file that the user picked. Compare
// identities before dispatch and again before enabling a browser upload.
#[derive(PartialEq)]
struct Version(u64, u64, u64, i64, i64, i64, i64);
fn version(path: &str) -> Option<Version> {
    let path = Path::new(path);
    if !path.is_absolute() || path.canonicalize().ok()? != path {
        return None;
    }
    let m = path.symlink_metadata().ok()?;
    m.is_file().then(|| {
        Version(
            m.dev(),
            m.ino(),
            m.size(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    })
}

struct Draft {
    id: u64,
    text: String,
    labels: Vec<String>,
    paths: Vec<String>,
    versions: Vec<Version>,
    sources: crate::attachments::DocumentSources,
    browser: bool,
    // Attachment spans are relative to the empty prompt, so editing the
    // message preserves every inline file and its original contents.
    files: Value,
    references: Vec<crate::suggestions::Reference>,
}
impl Draft {
    // A task message has its own editor. Never capture the chat's current
    // prompt, mentions, attachments or upload permissions for this action.
    fn plain(id: u64, text: String, browser: bool) -> Self {
        Self {
            id,
            text,
            browser,
            labels: Vec::new(),
            paths: Vec::new(),
            versions: Vec::new(),
            sources: Default::default(),
            files: server::steer("", "", "")["input"].take(),
            references: Vec::new(),
        }
    }

    fn capture(c: &Client, id: u64) -> Result<Self, &'static str> {
        let a = &c.ui.attachments;
        let paths = a.paths();
        let versions = paths
            .iter()
            .map(|p| version(p))
            .collect::<Option<_>>()
            .ok_or("Attachment unavailable. Remove it and attach the file again.")?;
        let mut args = server::steer("", "", "");
        a.append_to(&mut args);
        Ok(Self {
            id,
            text: content(&c.ui.prompt),
            labels: a.labels(),
            paths,
            versions,
            sources: a.document_sources(),
            browser: c.ui.browser.is_active(),
            files: args["input"].take(),
            references: a.references(&c.active.path),
        })
    }
    fn valid(&self) -> bool {
        self.sources.current()
            && self.paths.len() == self.versions.len()
            && self
                .paths
                .iter()
                .zip(&self.versions)
                .all(|(p, v)| version(p).as_ref() == Some(v))
    }
    fn input(&self) -> Value {
        let mut input = self.files.clone();
        let first = &mut input[0];
        let tail = first["text"].as_str().unwrap_or_default();
        first["text"] = Value::String(format!("{}{tail}", self.text));
        if let Some(spans) = first["text_elements"].as_array_mut() {
            for span in spans {
                for key in ["start", "end"] {
                    let pos = &mut span["byteRange"][key];
                    if let Some(n) = pos.as_u64() {
                        *pos = json!(n + self.text.len() as u64);
                    }
                }
            }
        }
        crate::suggestions::append(&mut input, &self.text, &self.references);
        input
    }
    fn summary(&self) -> String {
        let mut s = self
            .text
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(180)
            .collect::<String>();
        if !self.labels.is_empty() {
            if !s.is_empty() {
                s.push_str("  ·  ");
            }
            s.push_str(&self.labels.join(", "));
        }
        s
    }
    fn pasted(&self) -> Vec<String> {
        crate::items(&self.files)
            .iter()
            .filter_map(|f| f["url"].as_str().map(str::to_owned))
            .collect()
    }
    fn log(&self, c: &mut Client) {
        c.ui.recall.submitted(&self.text);
        c.active.log.user_with_files(&self.text, &self.labels);
        c.active.log.attached(self.paths.clone(), self.pasted());
    }
    fn size(&self) -> usize {
        self.text.len()
            + crate::items(&self.files)
                .iter()
                .map(|i| {
                    i["text"].as_str().map_or(0, str::len) + i["url"].as_str().map_or(0, str::len)
                })
                .sum::<usize>()
    }
}

struct Pending {
    thread: String,
    turn: String,
    draft: Draft,
}
struct QueuedSteer {
    thread: String,
    turn: String,
    job: u64,
    token: u64,
}
impl QueuedSteer {
    fn client_id(&self) -> String {
        // A retry can use the same job in the same turn. Correlate each
        // attempt independently so a late echo cannot confirm a new request.
        format!("native-{}-{}", self.turn, self.token)
    }
    fn confirms(&self, thread: Option<&str>, turn: Option<&str>, item: &Value) -> bool {
        thread == Some(self.thread.as_str())
            && turn == Some(self.turn.as_str())
            && matches!(
                item["type"].as_str(),
                Some("userMessage" | "steeringUserMessage")
            )
            && item["clientId"] == self.client_id()
    }
}
#[derive(Default)]
struct Queue {
    revision: u64,
    jobs: Vec<Draft>,
    index: usize,
}
impl Queue {
    fn edit(&mut self, index: usize, text: String) {
        self.jobs[index].text = text;
        self.revision += 1;
    }
    fn remove(&mut self, i: usize) -> Draft {
        self.revision += 1;
        let draft = self.jobs.remove(i);
        if self.index > i || self.index == self.jobs.len() {
            self.index = self.index.saturating_sub(1);
        }
        draft
    }
    fn select(&mut self, delta: isize, reorder: bool) {
        let n = self.index.saturating_add_signed(delta);
        if n < self.jobs.len() {
            if reorder {
                self.jobs.swap(self.index, n);
                self.revision += 1;
            }
            self.index = n;
        }
    }
}
#[derive(Default)]
pub struct State {
    pub server_queue: server_queue::State,
    queues: HashMap<String, Queue>,
    manager: Option<manager::Panel>,
    armed: Option<String>,
    pub launch: Option<u64>,
    pending: Option<Pending>,
    queued_steer: Option<QueuedSteer>,
    editing: Option<u64>,
}
impl State {
    pub fn sending(&self) -> bool {
        self.pending.is_some() || self.queued_steer.is_some()
    }

    pub fn count(&self, thread: &str) -> usize {
        self.queue(thread).map_or(0, |q| q.jobs.len())
    }
    pub fn armed(&self, thread: &str) -> bool {
        self.armed.as_deref() == Some(thread) && self.queued(thread)
    }
    pub fn close_manager(&mut self) {
        self.server_queue.close();
        if self.manager.take().is_some() {
            self.editing = None;
        }
    }
    fn enqueue(&mut self, thread: String, draft: Draft) {
        let q = self.queues.entry(thread.clone()).or_default();
        // Adding to a paused queue never unpauses the older jobs.
        if q.jobs.is_empty() {
            self.armed = Some(thread);
        }
        q.jobs.push(draft);
        q.revision += 1;
        q.index = q.jobs.len() - 1;
    }
    pub fn queued(&self, id: &str) -> bool {
        self.queue(id).is_some()
    }
    pub fn pause(&mut self) {
        self.armed = None;
    }
    pub fn finish(&mut self) {
        self.pause();
        self.launch = None;
        self.pending = None;
        self.queued_steer = None;
    }
    fn dequeue(&mut self, thread: &str, job: u64) -> Option<Draft> {
        let q = self.queues.get_mut(thread)?;
        let i = q.jobs.iter().position(|d| d.id == job)?;
        let draft = q.remove(i);
        if q.jobs.is_empty() {
            self.queues.remove(thread);
            if self.armed.as_deref() == Some(thread) {
                self.pause();
            }
        }
        Some(draft)
    }
    // Keep ownership in the queue until the matching request succeeds. A
    // rejected or missing acknowledgement must never auto-send a second copy.
    fn settle(&mut self, token: u64, delivered_to: Option<&str>) -> Option<Result<Draft, ()>> {
        let attempt = self.queued_steer.take_if(|s| s.token == token)?;
        if delivered_to == Some(attempt.turn.as_str())
            && let Some(draft) = self.dequeue(&attempt.thread, attempt.job)
        {
            return Some(Ok(draft));
        }
        self.pause();
        Some(Err(()))
    }
    fn queue(&self, thread: &str) -> Option<&Queue> {
        self.queues.get(thread).filter(|q| !q.jobs.is_empty())
    }
    fn active(&self, thread: &str) -> Option<&Draft> {
        let id = self.launch?;
        self.queue(thread)?.jobs.iter().find(|j| j.id == id)
    }
    pub fn bytes(&self, except: Option<u64>) -> usize {
        self.queues
            .values()
            .flat_map(|q| &q.jobs)
            .filter(|j| Some(j.id) != except)
            .map(Draft::size)
            .sum()
    }
    fn room(&self, bytes: usize, except: Option<u64>) -> bool {
        self.bytes(except).saturating_add(bytes) <= 128 * 1024 * 1024
    }
}

const FULL: &str = "The window’s queue is full (128 MiB). Remove a queued message to free space.";
const CHANGED: &str =
    "Queued attachment changed or disappeared. Remove the message and attach the file again.";
fn edit(parent: &impl IsA<gtk::Window>, tx: &Sender, draft: &Draft, adding: bool) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title(if adding {
            "Add queued message"
        } else {
            "Edit queued message"
        })
        .default_width(510)
        .default_height(270)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.append(&ui::label(
        if adding {
            "ADD TO PAUSED QUEUE"
        } else {
            "EDIT QUEUED MESSAGE"
        },
        "section",
    ));
    let editor = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .vexpand(true)
        .left_margin(8)
        .right_margin(8)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    editor.add_css_class("prompt");
    editor.buffer().set_text(&draft.text);
    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .min_content_height(110)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&editor)
        .build();
    let field = press::plate(&scroller, &editor, Style::Field);
    field.set_vexpand(true);
    body.append(&field);
    if !draft.labels.is_empty() {
        let files = ui::short(&draft.labels.join("  ·  "));
        files.set_tooltip_text(Some(&draft.labels.join("\n")));
        files.add_css_class("minor");
        body.append(&files);
    }
    let buttons = gtk::Box::new(Horizontal, 6);
    buttons.set_halign(gtk::Align::End);
    body.append(&buttons);
    let cancel = gtk::Button::new();
    let save = gtk::Button::new();
    press::key(&cancel, &ui::label("CANCEL", "action"), Style::Key);
    press::key(
        &save,
        &ui::label(if adding { "ADD" } else { "SAVE" }, "action"),
        Style::Primary,
    );
    save.set_tooltip_text(Some("Save  ·  Ctrl+Enter"));
    save.set_sensitive(!adding);
    buttons.append(&cancel);
    buttons.append(&save);
    let weak = w.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    let weak = w.downgrade();
    let ok = std::rc::Rc::new(std::cell::Cell::new(false));
    let accepted = ok.clone();
    save.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            accepted.set(true);
            w.close()
        }
    });
    if draft.labels.is_empty() {
        let weak = save.downgrade();
        editor.buffer().connect_changed(move |b| {
            if let Some(button) = weak.upgrade() {
                let text = b.text(&b.start_iter(), &b.end_iter(), false);
                let command = commands::parse(&text).is_some();
                button.set_sensitive(!text.trim().is_empty() && !command);
                button.set_tooltip_text(Some(if command {
                    "Use slash commands in the chat."
                } else {
                    "Save  ·  Ctrl+Enter"
                }));
            }
        });
    }
    let key = gtk::EventControllerKey::new();
    key.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = w.downgrade();
    let accept = save.downgrade();
    key.connect_key_pressed(move |_, k, _, state| {
        if matches!(k, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter)
            && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
        {
            if let Some(b) = accept.upgrade().filter(|b| b.is_sensitive()) {
                b.emit_clicked();
            }
            return glib::Propagation::Stop;
        }
        if k == gtk::gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(key);
    w.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    editor.grab_focus();
    let id = draft.id;
    let tx = tx.clone();
    w.connect_close_request(move |_| {
        let text = ok.get().then(|| content(&editor));
        emit(&tx, Event::Flow(Action::Edited(id, text, adding)));
        glib::Propagation::Proceed
    });
    w.present();
}

impl Client {
    fn flow_busy(&self) -> bool {
        self.ready
            && !self.web.active
            && self.active.phase == Phase::Running
            && !self.active.incoming
            && !self.active.compacting
            && self.active.handoff.is_none()
            && self.active.turn.is_some()
            && self.active.id.is_some()
    }
    fn flow_ready(&self) -> bool {
        self.flow_busy()
            && !self.blocked()
            && !self.active.flow.sending()
            && self.ui.attachments.ready()
            && (!self.ui.attachments.is_empty() || !content(&self.ui.prompt).trim().is_empty())
    }
    pub fn flow_sync(&self) {
        self.server_queue_sync();
        if let Some(panel) = &self.active.flow.manager {
            panel.sync(self);
        }
        let u = &self.ui;
        let bar = &u.flow;
        bar.target.take();
        let visible = self.flow_busy();
        bar.buttons.set_visible(visible);
        bar.steer.set_visible(self.active.code_review.is_none());
        bar.selectors.set_visible(!visible);
        bar.buttons.set_sensitive(visible && self.flow_ready());
        if self.active.flow.pending.is_some() && !self.web.active {
            u.prompt.set_editable(false);
            u.attachments.set_sensitive(false);
        }
        let Some(id) = self.active.id.as_deref().filter(|_| !self.web.active) else {
            bar.strip.set_visible(false);
            return;
        };
        let Some(q) = self.active.flow.queue(id) else {
            bar.strip.set_visible(false);
            return;
        };
        let i = q.index;
        let count = q.jobs.len();
        let running = self.active.flow.armed(id) && !self.blocked();
        let steering = self.active.flow.queued_steer.is_some();
        let state = if steering {
            "SENDING"
        } else if running {
            "QUEUE"
        } else {
            "PAUSED"
        };
        bar.counter
            .set_text(&format!("{state}  {}/{}", i + 1, count));
        let summary = q.jobs[i].summary();
        bar.summary.set_text(&summary);
        bar.preview
            .set_tooltip_text(Some(&format!("Edit queued message\n{summary}")));
        bar.previous.set_visible(count > 1);
        bar.next.set_visible(count > 1);
        bar.earlier.set_visible(count > 1);
        bar.later.set_visible(count > 1);
        bar.previous.set_sensitive(i > 0);
        bar.next.set_sensitive(i + 1 < count);
        bar.earlier.set_sensitive(i > 0);
        bar.later.set_sensitive(i + 1 < count);
        bar.start.set_visible(self.active.phase == Phase::Idle);
        bar.now
            .set_visible(visible && self.active.code_review.is_none());
        let can_steer = self.can_steer_queued();
        bar.now.set_sensitive(can_steer);
        bar.now.set_opacity(if can_steer { 1.0 } else { 0.45 });
        if can_steer && let Some(turn) = self.active.turn.as_ref() {
            bar.target.replace(Some((q.jobs[i].id, turn.clone())));
        }
        let can_start = self.ready && !self.blocked();
        bar.start.set_sensitive(can_start);
        bar.start.set_opacity(if can_start { 1.0 } else { 0.45 });
        bar.strip.set_sensitive(
            !steering && self.active.flow.launch.is_none() && self.active.flow.editing.is_none(),
        );
        bar.strip.set_visible(true);
    }
    pub fn flow_action(&mut self, action: Action) {
        match action {
            Action::Open => return self.open_queue(),
            Action::Server(action) => return self.server_queue_action(action),
            Action::Manage(generation, intent) => return self.manage_queue(generation, intent),
            _ => {}
        }
        if let Action::SteeringExpired(token) = action {
            self.settle_queued_steer(token, None);
            return;
        }
        if matches!(action, Action::Queue) && self.active.phase == Phase::Idle {
            self.send();
            return;
        }
        if self.web.active {
            return;
        }
        if matches!(action, Action::Queue | Action::Steer) {
            self.flow_submit(matches!(action, Action::Queue));
            return;
        }
        let Some(id) = self.active.id.clone() else {
            return;
        };
        if self.active.flow.launch.is_some() || self.active.flow.queued_steer.is_some() {
            return;
        }
        if let Action::Edited(key, text, adding) = action {
            if self.active.flow.editing != Some(key) {
                return;
            }
            self.active.flow.editing = None;
            if adding {
                if let Some(text) =
                    text.filter(|text| !text.trim().is_empty() && commands::parse(text).is_none())
                    && self.active.flow.manager.is_some()
                    && self.visible_page()
                    && !self.active.flow.armed(&id)
                    && !self.active.flow.sending()
                {
                    if self
                        .active
                        .flow
                        .room(self.other_queue_bytes().saturating_add(text.len()), None)
                    {
                        self.active.flow.enqueue(id, Draft::plain(key, text, false));
                        self.active.flow.pause();
                    } else {
                        self.ui.message(FULL, true);
                    }
                }
                return;
            }
            if let Some(text) = text
                && let Some(q) = self.active.flow.queue(&id)
                && let Some(i) = q.jobs.iter().position(|d| d.id == key)
            {
                let draft = &q.jobs[i];
                let size = draft.size() - draft.text.len() + text.len();
                if !self
                    .active
                    .flow
                    .room(self.other_queue_bytes().saturating_add(size), Some(key))
                {
                    self.ui.message(FULL, true);
                } else if (!text.trim().is_empty() || !draft.labels.is_empty())
                    && let Some(q) = self.active.flow.queues.get_mut(&id)
                {
                    q.edit(i, text);
                }
            }
            return;
        }
        if self.active.flow.editing.is_some() {
            return;
        }
        let Some(q) = self
            .active
            .flow
            .queues
            .get_mut(&id)
            .filter(|q| !q.jobs.is_empty())
        else {
            return;
        };
        match action {
            Action::Previous => q.select(-1, false),
            Action::Next => q.select(1, false),
            Action::Earlier => q.select(-1, true),
            Action::Later => q.select(1, true),
            Action::Remove => {
                q.remove(q.index);
                if q.jobs.is_empty() {
                    self.active.flow.queues.remove(&id);
                    self.active.flow.pause();
                }
            }
            Action::Edit => {
                let draft = &q.jobs[q.index];
                self.active.flow.editing = Some(draft.id);
                if let Some(panel) = &self.active.flow.manager {
                    edit(&panel.window, &self.active.tx, draft, false);
                } else {
                    edit(&self.ui.window, &self.active.tx, draft, false);
                }
            }
            Action::Start => {
                let key = q.jobs[q.index].id;
                self.flow_start(key, true);
            }
            Action::SteerQueued(job, turn) if q.jobs[q.index].id == job => {
                self.steer_queued(id, turn, job);
            }
            _ => {}
        }
    }
    fn can_steer_queued(&self) -> bool {
        self.visible_page() && self.can_message_turn()
    }
    fn can_message_turn(&self) -> bool {
        self.flow_busy()
            && self.active.code_review.is_none()
            && !self.blocked()
            && !self.active.flow.sending()
            && self.active.flow.editing.is_none()
            && self.active.flow.launch.is_none()
    }

    // Called after the Tasks panel checks page, thread and turn. The total
    // must be measured before with_hidden swaps out the foreground page.
    pub(crate) fn task_message(
        &mut self,
        text: String,
        queue: bool,
        window_bytes: usize,
    ) -> Result<crate::board::Delivery, &'static str> {
        use crate::board::Delivery;
        if !self.can_message_turn() || !self.server.connected() {
            return Err("Turn unavailable. Check this chat before sending.");
        }
        if !queue && (self.ui.questions.count() > 0 || self.active.reviews.counts().0 > 0) {
            return Err("A decision is waiting. Open the chat or queue a follow-up.");
        }
        if text.trim().is_empty() || commands::parse(&text).is_some() {
            return Err("Enter a message. Use slash commands in the chat.");
        }
        let (Some(thread), Some(turn)) = (self.active.id.clone(), self.active.turn.clone()) else {
            return Err("This turn has ended.");
        };
        if window_bytes.saturating_add(text.len()) > 128 * 1024 * 1024 {
            return Err(FULL);
        }
        self.serial += 1;
        let job = self.serial;
        let draft = Draft::plain(job, text, self.ui.browser.is_active());
        self.active.flow.enqueue(thread.clone(), draft);
        if queue {
            return Ok(Delivery::Queued(self.active.flow.armed(&thread)));
        }
        // Keep a copy in the queue until an exact echo or response confirms
        // the steer. Uncertain delivery pauses the queue for manual review.
        self.deliver_job(thread, turn, job);
        Ok(Delivery::Sending(self.serial))
    }

    fn steer_queued(&mut self, thread: String, turn: String, job: u64) {
        if !self.can_steer_queued() || self.active.turn.as_ref() != Some(&turn) {
            return;
        }
        self.deliver_job(thread, turn, job);
    }
    fn deliver_job(&mut self, thread: String, turn: String, job: u64) {
        let Some(draft) = self
            .active
            .flow
            .queue(&thread)
            .and_then(|q| q.jobs.get(q.index))
            .filter(|d| d.id == job)
        else {
            return;
        };
        if !draft.valid() {
            self.active.flow.pause();
            self.ui.message(CHANGED, true);
            return;
        }
        // Use the queued snapshot exclusively. A draft can have identical
        // text or files and must remain independent even on success.
        let mut args = server::steer(&thread, &turn, "");
        args["input"] = draft.input();
        let token = self.serial + 1;
        let attempt = QueuedSteer {
            thread,
            turn,
            job,
            token,
        };
        args["clientUserMessageId"] = json!(attempt.client_id());
        self.active.flow.queued_steer = Some(attempt);
        self.request(Request::Flow(token), "turn/steer", args);
        self.ui.message("Sending queued message…", false);
        let tx = self.active.tx.clone();
        glib::timeout_add_seconds_local_once(30, move || {
            emit(&tx, Event::Flow(Action::SteeringExpired(token)));
        });
    }
    fn flow_submit(&mut self, queued: bool) {
        if !queued && self.active.code_review.is_some() {
            self.ui.message(
                "A review is running. Use Ctrl+Enter to queue a follow-up.",
                false,
            );
            return;
        }
        if !self.flow_ready() || !self.ui.attachments.validate() {
            return;
        }
        let (Some(thread), Some(turn)) = (self.active.id.clone(), self.active.turn.clone()) else {
            return;
        };
        if commands::parse(&content(&self.ui.prompt)).is_some() {
            self.ui
                .message("Use slash commands when the turn finishes.", true);
            return;
        }
        self.serial += 1;
        let id = self.serial;
        let draft = match Draft::capture(self, id) {
            Ok(draft) => draft,
            Err(e) => {
                self.ui.message(e, true);
                return;
            }
        };
        if queued {
            if !self
                .active
                .flow
                .room(self.other_queue_bytes().saturating_add(draft.size()), None)
            {
                self.ui.message(FULL, true);
                return;
            }
            self.active.flow.enqueue(thread.clone(), draft);
            self.ui.attachments.clear();
            self.ui.set_expanded(false);
            self.ui.prompt.buffer().set_text("");
            self.ui.prompt.grab_focus();
            self.ui.message(
                if self.active.flow.armed(&thread) {
                    "Queued in this window"
                } else {
                    "Added to paused queue  ·  Ctrl+Shift+Q to manage"
                },
                false,
            );
        } else {
            let mut args = server::steer(&thread, &turn, "");
            args["input"] = draft.input();
            args["clientUserMessageId"] = json!(format!("native-{turn}-{id}"));
            self.active.flow.pending = Some(Pending {
                thread,
                turn,
                draft,
            });
            self.request(Request::Flow(id), "turn/steer", args);
            self.ui.message("Steering…", false);
        }
    }
    fn settle_queued_steer(&mut self, token: u64, delivered_to: Option<&str>) -> bool {
        if let Some(result) = self.active.flow.settle(token, delivered_to) {
            self.board.delivered(token, result.is_ok());
            if matches!(self.pending.get(&token), Some(Request::Flow(n)) if *n == token) {
                self.pending.remove(&token);
                self.tasks.requests.remove(&token);
            }
            match result {
                Ok(draft) => {
                    draft.log(self);
                    self.ui.bottom();
                    let message = if draft.browser && !draft.paths.is_empty() {
                        "Steered · no new browser upload permissions"
                    } else {
                        "Queued message delivered"
                    };
                    self.ui.message(message, false);
                }
                Err(()) => self.ui.message(
                    "Queue paused · delivery unconfirmed. Check the chat before retrying.",
                    true,
                ),
            }
            return true;
        }
        false
    }
    // The committed user item may precede the RPC reply. Consume the same
    // attempt once so the steer stays above the resulting assistant message.
    pub fn flow_delivery(&mut self, item: &Value) {
        if let Some(attempt) = self.active.flow.queued_steer.as_ref()
            && attempt.confirms(self.active.id.as_deref(), self.active.turn.as_deref(), item)
        {
            let token = attempt.token;
            let turn = attempt.turn.clone();
            if self.settle_queued_steer(token, Some(&turn)) {
                self.sync();
            }
        }
    }
    pub fn flow_reply(&mut self, id: u64, v: &Value) {
        let delivered_to = if v["error"].is_null() {
            v["result"]["turnId"].as_str()
        } else {
            None
        };
        if self.settle_queued_steer(id, delivered_to) {
            return;
        }
        if self.active.flow.pending.as_ref().map(|p| p.draft.id) != Some(id) {
            return;
        }
        let Some(Pending {
            thread,
            turn,
            draft,
        }) = self.active.flow.pending.take()
        else {
            return;
        };
        let current =
            self.active.id.as_ref() == Some(&thread) && self.active.turn.as_ref() == Some(&turn);
        let accepted = current && delivered_to == Some(turn.as_str());
        self.active.phone_delivery.steer_reply(id, accepted);
        if !current {
            return;
        }
        if !accepted {
            let reason = v["error"]["message"].as_str().unwrap_or("Turn changed");
            self.ui.message(&format!("Draft kept · {reason}"), true);
            self.ui.prompt.grab_focus();
            return;
        }
        draft.log(self);
        // Keep the original browser grant and any active browser operation.
        if content(&self.ui.prompt) == draft.text {
            self.ui.set_expanded(false);
            self.ui.prompt.buffer().set_text("");
        }
        if self.ui.attachments.ready()
            && self.ui.attachments.paths() == draft.paths
            && self.ui.attachments.document_sources() == draft.sources
            && self.ui.attachments.labels() == draft.labels
            && self.ui.attachments.pasted() == draft.pasted()
        {
            self.ui.attachments.clear();
        }
        self.ui.prompt.grab_focus();
        self.ui.bottom();
        self.ui.message(
            if draft.browser && !draft.paths.is_empty() {
                "Steered · queue files to enable browser uploads"
            } else {
                "Steered"
            },
            false,
        );
    }
    fn flow_start(&mut self, key: u64, continue_queue: bool) {
        if self.active.phase != Phase::Idle
            || !self.ready
            || self.web.active
            || self.blocked()
            || self.active.flow.editing.is_some()
            || self.active.flow.launch.is_some()
            || self.active.flow.queued_steer.is_some()
            || self.active.retrying.is_some()
        {
            return;
        }
        let Some(id) = self.active.id.clone() else {
            return;
        };
        let Some(draft) = self
            .active
            .flow
            .queue(&id)
            .and_then(|q| q.jobs.iter().find(|j| j.id == key))
        else {
            return;
        };
        if !Path::new(&self.active.path).is_dir() {
            self.ui.message("Project folder is unavailable.", true);
            return;
        }
        if !draft.valid() {
            self.ui.message(CHANGED, true);
            return;
        }
        self.active.staged = draft.text.clone();
        self.active.flow.launch = Some(key);
        self.active.flow.armed = continue_queue.then_some(id);
        self.begin_turn();
    }
    pub fn flow_prepare(&mut self, args: &mut Value) -> bool {
        if self.active.flow.launch.is_none() {
            return true;
        }
        if self.blocked() {
            self.finish();
            return false;
        }
        let Some(draft) = self
            .active
            .id
            .as_deref()
            .and_then(|key| self.active.flow.active(key))
            .filter(|d| d.valid())
        else {
            self.finish();
            self.ui.message(CHANGED, true);
            return false;
        };
        args["input"] = draft.input();
        args["clientUserMessageId"] =
            json!(format!("native-queue-{}-{}", std::process::id(), draft.id));
        true
    }
    pub fn flow_running(&mut self) -> bool {
        let Some(key) = self.active.flow.launch.take() else {
            return false;
        };
        // Only dequeue once the server accepted the turn. Leave any new
        // text and attachments in the main editor exactly as they were.
        let Some(id) = self.active.id.as_deref() else {
            return true;
        };
        let Some(draft) = self.active.flow.dequeue(id, key) else {
            return true;
        };
        if draft.browser && self.ui.browser.is_active() && draft.valid() {
            self.active.browser.begin(&draft.text, draft.paths.clone());
        }
        draft.log(self);
        true
    }
    pub fn flow_complete(&mut self, p: &Value) {
        let may_continue = self.flow_busy()
            && !matches!(
                self.active.goal.outcome,
                Some(crate::Alert::GoalBlocked | crate::Alert::GoalLimit)
            )
            && !self.blocked()
            && self.active.flow.editing.is_none()
            && self.active.flow.pending.is_none()
            && self.active.flow.queued_steer.is_none()
            && p["turn"]["status"] == "completed"
            && p["turn"]["error"].is_null()
            && self.active.flow.armed == self.active.id;
        let next = self
            .active
            .id
            .as_deref()
            .and_then(|id| self.active.flow.queue(id))
            .and_then(|q| q.jobs.first())
            .map(|d| d.id);
        let continuing_goal = self.goal_intermediate(p);
        // A terminal status can arrive just ahead of a successful steering
        // response. Keep its identity until acknowledged, leaving later jobs
        // paused. Ordinary finish() on disconnect retires the attempt.
        let pending = self.active.flow.queued_steer.take();
        self.finish();
        self.active.flow.queued_steer = pending;
        if may_continue && continuing_goal {
            self.active.flow.armed = self.active.id.clone();
        } else if may_continue && let Some(key) = next {
            self.flow_start(key, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tasks_message_is_only_the_typed_text() {
        let text = "Select the sample\nŁódź";
        let draft = Draft::plain(42, text.into(), true);
        assert_eq!(draft.input(), server::steer("other", "turn", text)["input"]);
        assert_eq!(draft.size(), text.len());
        assert!(draft.paths.is_empty() && draft.labels.is_empty() && draft.valid());
    }

    fn draft(id: u64) -> Draft {
        Draft {
            id,
            text: "Żółć".into(),
            labels: vec![],
            paths: vec![],
            versions: vec![],
            sources: Default::default(),
            browser: false,
            references: vec![],
            files: json!([{"type":"text","text":"file","text_elements":[{"byteRange":{"start":0,"end":4}}]},
                        {"type":"image","url":"data:image/png;base64,AAAA"}]),
        }
    }
    #[test]
    fn edit_keeps_attachment_offsets_in_bytes() {
        let mut d = draft(1);
        for text in ["Żółć", "a", "🦊\n", ""] {
            d.text = text.into();
            let input = d.input();
            assert_eq!(input[0]["text"], format!("{text}file"));
            assert_eq!(
                input[0]["text_elements"][0]["byteRange"],
                json!({"start":text.len(),"end":text.len()+4})
            );
            assert_eq!(input[1], d.files[1]);
        }
    }
    #[test]
    fn move_browse_and_remove_keep_selection_in_bounds() {
        let mut q = Queue {
            revision: 0,
            jobs: vec![draft(1), draft(2), draft(3)],
            index: 0,
        };
        q.select(-1, true);
        q.select(1, false);
        q.select(-1, true);
        assert_eq!(q.jobs[0].id, 2);
        q.select(1, true);
        q.select(1, false);
        q.select(1, true);
        assert_eq!(q.index, 2);
        assert_eq!(q.remove(0).id, 1);
        assert_eq!(q.jobs[q.index].id, 3);
        q.remove(q.index);
        assert_eq!(q.index, 0);
        assert_eq!(q.remove(0).id, 2);
        assert_eq!(q.index, 0);
    }
    #[test]
    fn cancelled_launch_keeps_thread_specific_message() {
        let mut s = State::default();
        s.queues.entry("a".into()).or_default().jobs.push(draft(7));
        s.armed = Some("a".into());
        s.launch = Some(7);
        assert!(s.active("b").is_none());
        assert_eq!(s.active("a").unwrap().id, 7);
        s.finish();
        assert!(s.launch.is_none() && s.armed.is_none());
        assert_eq!(s.queue("a").unwrap().jobs[0].id, 7);
    }

    fn steering() -> State {
        let mut s = State::default();
        s.queues.insert(
            "a".into(),
            Queue {
                revision: 0,
                jobs: vec![draft(1), draft(2), draft(3)],
                index: 1,
            },
        );
        s.queues.entry("b".into()).or_default().jobs.push(draft(7));
        s.armed = Some("a".into());
        s.queued_steer = Some(QueuedSteer {
            token: 42,
            thread: "a".into(),
            turn: "t".into(),
            job: 2,
        });
        s
    }

    #[test]
    fn appending_to_a_paused_queue_never_rearms_it() {
        let mut s = State::default();
        s.enqueue("a".into(), draft(1));
        assert!(s.armed("a"));
        s.pause();
        s.enqueue("a".into(), draft(2));
        assert_eq!(s.count("a"), 2);
        assert!(!s.armed("a"));
        assert_eq!(s.count("b"), 0);
        assert!(!s.armed("b"));
        s.enqueue("b".into(), draft(3));
        assert!(s.armed("b"));
        assert!(!s.armed("a"));
        s.finish();
        s.enqueue("b".into(), draft(4));
        assert_eq!(s.count("b"), 2);
        assert!(!s.armed("b"));
    }

    #[test]
    fn unconfirmed_steer_stays_paused_after_another_job_is_added() {
        let mut s = steering();
        assert!(matches!(s.settle(42, None), Some(Err(()))));
        s.enqueue("a".into(), draft(4));
        assert!(!s.armed("a"));
        assert_eq!(s.count("a"), 4);
        assert_eq!(s.queue("a").unwrap().jobs[1].id, 2);
    }

    #[test]
    fn only_a_matching_server_echo_can_confirm_queued_delivery() {
        let s = steering();
        let attempt = s.queued_steer.unwrap();
        let echo = json!({"type":"userMessage","clientId":attempt.client_id()});
        assert!(attempt.confirms(Some("a"), Some("t"), &echo));
        assert!(!attempt.confirms(Some("b"), Some("t"), &echo));
        assert!(!attempt.confirms(Some("a"), Some("other"), &echo));
        assert!(!attempt.confirms(
            Some("a"),
            Some("t"),
            &json!({"type":"userMessage","clientId":"native-t-41"})
        ));
        assert!(!attempt.confirms(
            Some("a"),
            Some("t"),
            &json!({"type":"agentMessage","clientId":attempt.client_id()})
        ));
    }
    #[test]
    fn queued_steer_removes_only_the_acknowledged_job() {
        let mut s = steering();
        assert!(s.settle(41, Some("t")).is_none());
        assert_eq!(s.queue("a").unwrap().jobs.len(), 3);
        assert_eq!(s.settle(42, Some("t")).unwrap().unwrap().id, 2);
        assert!(s.settle(42, Some("t")).is_none());
        let q = s.queue("a").unwrap();
        assert_eq!(q.jobs.iter().map(|j| j.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(q.jobs[q.index].id, 3);
        assert_eq!(s.armed.as_deref(), Some("a"));
        assert_eq!(s.queue("b").unwrap().jobs[0].id, 7);
    }
    #[test]
    fn failed_or_expired_steer_preserves_jobs_and_pauses_dispatch() {
        for reply in [None, Some("different")] {
            let mut s = steering();
            assert!(s.settle(42, reply).unwrap().is_err());
            assert!(s.armed.is_none());
            assert!(s.queued_steer.is_none());
            assert!(s.settle(42, Some("t")).is_none());
            let q = s.queue("a").unwrap();
            assert_eq!(q.jobs.len(), 3);
            assert_eq!(q.jobs[q.index].id, 2);
        }
    }
    #[test]
    fn disconnect_retires_an_attempt_without_replaying() {
        let mut s = steering();
        s.finish();
        assert!(s.settle(42, Some("t")).is_none());
        assert!(s.armed.is_none());
        assert_eq!(s.queue("a").unwrap().jobs[1].id, 2);
    }
    #[test]
    fn changed_or_missing_attachments_are_unusable() {
        let mut d = draft(4);
        let file = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        std::fs::write(&file, b"sample").unwrap();
        let path = file.canonicalize().unwrap().to_string_lossy().to_string();
        d.paths.push(path.clone());
        assert!(!d.valid());
        d.versions.push(version(&path).unwrap());
        assert!(d.valid());
        std::fs::write(&file, b"replacement").unwrap();
        assert!(!d.valid());
        std::fs::remove_file(file).unwrap();
        assert!(!d.valid());
    }
}
