//! Follow-ups belong to their original thread. The server immediately drains its
//! own queue even after failures, before the client can apply usage limits.
//! Keep these jobs in this window and use the normal checked turn/start path.
use crate::{
    Client, Event, Phase, Request, Sender, commands, emit,
    press::{self, Style},
    server,
    ui::{self, content},
};
use gtk::{Orientation::Horizontal, glib, prelude::*};
use serde_json::{Value, json};
use std::{collections::HashMap, os::unix::fs::MetadataExt, path::Path};

pub enum Action {
    Steer,
    Queue,
    Previous,
    Next,
    Earlier,
    Later,
    Edit,
    Edited(u64, Option<String>),
    Remove,
    Start,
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
        press::key(&steer, &ui::label("STEER", "action"), Style::Key);
        buttons.append(&steer);
        let queue = button(
            tx,
            gtk::Button::new(),
            "Send after a successful turn · Ctrl+Enter\nPending messages stay in this window.",
            || Action::Queue,
        );
        press::key(&queue, &ui::label("QUEUE", "action"), Style::Key);
        buttons.append(&queue);
        let strip = gtk::Box::new(Horizontal, 3);
        strip.add_css_class("reviews");
        let counter = ui::label("", "section");
        counter.set_tooltip_text(Some(
            "Queued messages stay in this window. Stop or a usage limit pauses them.",
        ));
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
        for b in [
            &previous, &next, &preview, &earlier, &later, &remove, &start,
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
    browser: bool,
    // Attachment spans are relative to the empty prompt, so editing the
    // message preserves every inline file and its original contents.
    files: Value,
    references: Vec<crate::suggestions::Reference>,
}
impl Draft {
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
            browser: c.ui.browser.is_active(),
            files: args["input"].take(),
            references: a.references(&c.active.path),
        })
    }
    fn valid(&self) -> bool {
        self.paths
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
#[derive(Default)]
struct Queue {
    jobs: Vec<Draft>,
    index: usize,
}
impl Queue {
    fn remove(&mut self, i: usize) -> Draft {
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
            }
            self.index = n;
        }
    }
}
#[derive(Default)]
pub struct State {
    queues: HashMap<String, Queue>,
    armed: Option<String>,
    pub launch: Option<u64>,
    pending: Option<Pending>,
    editing: Option<u64>,
}
impl State {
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
fn edit(parent: &gtk::ApplicationWindow, tx: &Sender, draft: &Draft) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title("Edit queued message")
        .default_width(510)
        .default_height(270)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.append(&ui::label("EDIT QUEUED MESSAGE", "section"));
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
    press::key(&save, &ui::label("SAVE", "action"), Style::Primary);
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
                button.set_sensitive(
                    !b.text(&b.start_iter(), &b.end_iter(), false)
                        .trim()
                        .is_empty(),
                );
            }
        });
    }
    let key = gtk::EventControllerKey::new();
    let weak = w.downgrade();
    key.connect_key_pressed(move |_, k, _, _| {
        if k == gtk::gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(key);
    w.set_child(Some(&body));
    let id = draft.id;
    let tx = tx.clone();
    w.connect_close_request(move |_| {
        let text = ok.get().then(|| content(&editor));
        emit(&tx, Event::Flow(Action::Edited(id, text)));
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
            && self.active.flow.pending.is_none()
            && self.ui.attachments.ready()
            && (!self.ui.attachments.is_empty() || !content(&self.ui.prompt).trim().is_empty())
    }
    pub fn flow_sync(&self) {
        let u = &self.ui;
        let bar = &u.flow;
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
        let running = self.active.flow.armed.as_deref() == Some(id) && !self.blocked();
        let state = if running { "QUEUE" } else { "PAUSED" };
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
        let can_start = self.ready && !self.blocked();
        bar.start.set_sensitive(can_start);
        bar.start.set_opacity(if can_start { 1.0 } else { 0.45 });
        bar.strip
            .set_sensitive(self.active.flow.launch.is_none() && self.active.flow.editing.is_none());
        bar.strip.set_visible(true);
    }
    pub fn flow_action(&mut self, action: Action) {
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
        if self.active.flow.launch.is_some() {
            return;
        }
        if let Action::Edited(key, text) = action {
            if self.active.flow.editing != Some(key) {
                return;
            }
            self.active.flow.editing = None;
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
                    q.jobs[i].text = text;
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
                edit(&self.ui.window, &self.active.tx, draft);
            }
            Action::Start => {
                let key = q.jobs[q.index].id;
                self.flow_start(key);
            }
            _ => {}
        }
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
            let q = self.active.flow.queues.entry(thread.clone()).or_default();
            if q.jobs.is_empty() {
                self.active.flow.armed = Some(thread);
            }
            q.jobs.push(draft);
            q.index = q.jobs.len() - 1;
            self.ui.attachments.clear();
            self.ui.prompt.buffer().set_text("");
            self.ui.prompt.grab_focus();
            self.ui.message("Queued in this window", false);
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
    pub fn flow_reply(&mut self, id: u64, v: &Value) {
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
        if self.active.id.as_ref() != Some(&thread) || self.active.turn.as_ref() != Some(&turn) {
            return;
        }
        if !v["error"].is_null() || v["result"]["turnId"].as_str() != Some(turn.as_str()) {
            let reason = v["error"]["message"].as_str().unwrap_or("Turn changed");
            self.ui.message(&format!("Draft kept · {reason}"), true);
            self.ui.prompt.grab_focus();
            return;
        }
        draft.log(self);
        // Keep the original browser grant and any active browser operation.
        if content(&self.ui.prompt) == draft.text {
            self.ui.prompt.buffer().set_text("");
        }
        if self.ui.attachments.ready()
            && self.ui.attachments.paths() == draft.paths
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
    fn flow_start(&mut self, key: u64) {
        if self.active.phase != Phase::Idle
            || !self.ready
            || self.web.active
            || self.blocked()
            || self.active.flow.editing.is_some()
            || self.active.flow.launch.is_some()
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
        self.active.flow.armed = Some(id);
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
        let Some(q) = self.active.flow.queues.get_mut(id) else {
            return true;
        };
        let Some(index) = q.jobs.iter().position(|j| j.id == key) else {
            return true;
        };
        let draft = q.remove(index);
        if q.jobs.is_empty() {
            self.active.flow.queues.remove(id);
            self.active.flow.pause();
        }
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
        self.finish();
        if may_continue && continuing_goal {
            self.active.flow.armed = self.active.id.clone();
        } else if may_continue && let Some(key) = next {
            self.flow_start(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft(id: u64) -> Draft {
        Draft {
            id,
            text: "Żółć".into(),
            labels: vec![],
            paths: vec![],
            versions: vec![],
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
}
