//! A live view of this chat's queue. Rows follow job IDs, never a stale
//! position. Pause and resume target one specific running turn.
use super::{Action, Client, Draft, Event, Phase, Sender, Style, emit, press, saved, ui};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::cell::RefCell;

const PAGE: usize = 4;
#[derive(Clone)]
pub enum Intent {
    Server,
    Close,
    Add,
    Load,
    AskSave,
    AskErase,
    Write(Vec<String>),
    Arm(String, bool),
    Job(u64, Job),
}
#[derive(Clone)]
pub enum Job {
    Select,
    Earlier,
    Later,
    Edit,
    Remove,
    Start,
    RunOne,
    Steer(String),
}

#[derive(PartialEq)]
struct Snapshot {
    page: Vec<u64>,
    index: usize,
    count: usize,
    armed: bool,
    sending: bool,
    editing: bool,
    run: Option<String>,
    can_start: bool,
    can_steer: bool,
    blocked: bool,
}

pub(super) struct Panel {
    pub(super) window: gtk::Window,
    generation: u64,
    thread: String,
    tx: Sender,
    rows: gtk::Box,
    copies: gtk::Box,
    saved: Option<saved::Saved>,
    issue: Option<&'static str>,
    feedback: std::cell::Cell<Option<&'static str>>,
    footer: gtk::Box,
    headline: gtk::Label,
    note: gtk::Label,
    last: RefCell<Option<Snapshot>>,
}
impl Drop for Panel {
    fn drop(&mut self) {
        if self.window.is_visible() {
            self.window.close();
        }
    }
}

fn key(text: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}

impl Panel {
    fn new(c: &Client, generation: u64, thread: String) -> Self {
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(680)
            .default_height(440)
            .title("Message queue")
            .build();
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(20);
        body.set_margin_end(22);
        body.set_margin_top(16);
        body.set_margin_bottom(21);
        let header = gtk::Box::new(H, 12);
        header.append(&ui::label("MESSAGE QUEUE", "section"));
        let headline = ui::short("");
        headline.add_css_class("title");
        header.append(&headline);
        let copies = gtk::Box::new(H, 5);
        header.append(&copies);
        let close = crate::icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        header.append(&close);
        body.append(&header);
        let rows = gtk::Box::new(V, 6);
        body.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&rows)
                .build(),
        );
        let note = ui::label("", "minor");
        note.set_wrap(true);
        body.append(&note);
        let footer = gtk::Box::new(H, 8);
        footer.set_height_request(34);
        body.append(&footer);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let w = window.downgrade();
        let shortcuts = c.active.tx.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                let intent = match key {
                    gdk::Key::n => Intent::Add,
                    gdk::Key::s => Intent::AskSave,
                    gdk::Key::l => Intent::Load,
                    _ => return glib::Propagation::Proceed,
                };
                emit(&shortcuts, Event::Flow(Action::Manage(generation, intent)));
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::Escape
                && let Some(w) = w.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let tx = c.active.tx.clone();
        window.connect_close_request(move |_| {
            emit(&tx, Event::Flow(Action::Manage(generation, Intent::Close)));
            glib::Propagation::Proceed
        });
        let (saved, issue) = match saved::Saved::open(&c.identity, &thread) {
            Ok(saved) => (saved, None),
            Err(e) => (None, Some(e)),
        };
        Self {
            copies,
            saved,
            issue,
            feedback: Default::default(),
            window,
            generation,
            thread,
            tx: c.active.tx.clone(),
            rows,
            footer,
            headline,
            note,
            last: RefCell::default(),
        }
    }

    fn confirm(&self, texts: Vec<String>) {
        let replacing = self.saved.as_ref().is_some_and(|s| !s.texts.is_empty());
        let (title, details, yes) = if texts.is_empty() {
            (
                "Erase the saved copy?",
                "This removes the copy on this device. Messages in this window stay in the queue.",
                "Erase copy",
            )
        } else {
            (
                if replacing {
                    "Replace the saved queue?"
                } else {
                    "Save this queue on this device?"
                },
                "This stores all message text, including sensitive details, in a private local file for this chat. The copy stays unchanged after sending. Loading it later leaves the queue paused and excludes browser permissions.",
                if replacing {
                    "Replace copy"
                } else {
                    "Save copy"
                },
            )
        };
        let tx = self.tx.clone();
        let g = self.generation;
        gtk::AlertDialog::builder()
            .message(title)
            .detail(details)
            .buttons(["Cancel", yes])
            .cancel_button(0)
            .default_button(0)
            .build()
            .choose(Some(&self.window), gtk::gio::Cancellable::NONE, move |r| {
                if matches!(r, Ok(1)) {
                    emit(&tx, Event::Flow(Action::Manage(g, Intent::Write(texts))));
                }
            });
    }

    fn tools(&self, s: &Snapshot) {
        while let Some(w) = self.copies.first_child() {
            self.copies.remove(&w)
        }
        self.copies.set_sensitive(!s.sending && !s.editing);
        self.copies.append(&self.bind(
            key("+ ADD", Style::Key),
            if s.armed {
                "Pause the queue before adding here"
            } else {
                "Add a text message without sending it  ·  Ctrl+N"
            },
            !s.armed,
            Intent::Add,
        ));
        self.copies.append(&self.bind(
            key("SERVER", Style::Key),
            "Review messages held by the Codex server",
            true,
            Intent::Server,
        ));
        let Some(copy) = &self.saved else { return };
        let count = copy.texts.len();
        if s.count == 0 && count > 0 {
            self.copies.append(&self.bind(
                key(&format!("LOAD  {count}"), Style::Key),
                "Restore this chat’s saved messages into a paused queue  ·  Ctrl+L",
                true,
                Intent::Load,
            ));
        } else if s.count > 0 {
            self.copies.append(&self.bind(
                key(if count > 0 { "REPLACE…" } else { "SAVE…" }, Style::Key),
                if s.armed {
                    "Pause to save a text copy"
                } else {
                    "Save a local copy of this chat’s text queue  ·  Ctrl+S"
                },
                !s.armed,
                Intent::AskSave,
            ));
        }
        if count > 0 {
            self.copies.append(&self.bind(
                crate::icons::button("user-trash-symbolic"),
                &format!("Erase saved copy  ·  {count} messages"),
                true,
                Intent::AskErase,
            ));
        }
    }

    fn bind(&self, b: gtk::Button, hint: &str, enabled: bool, action: Intent) -> gtk::Button {
        let tx = self.tx.clone();
        let g = self.generation;
        b.set_tooltip_text(Some(hint));
        b.set_sensitive(enabled);
        if !enabled {
            b.set_opacity(0.42);
        }
        b.connect_clicked(move |_| emit(&tx, Event::Flow(Action::Manage(g, action.clone()))));
        b
    }

    fn row(&self, draft: &Draft, pos: usize, s: &Snapshot) {
        let selected = pos == s.index;
        let row = gtk::Box::new(H, 5);
        let text = gtk::Box::new(V, 3);
        if selected {
            text.add_css_class("project");
        }
        text.set_margin_start(14);
        text.set_margin_end(22);
        text.set_margin_top(9);
        text.set_margin_bottom(9);
        let heading = gtk::Box::new(H, 9);
        heading.append(&ui::label(&format!("{:02}", pos + 1), "section"));
        let summary = draft.text.trim().lines().next().unwrap_or("Attachments");
        let preview = ui::short(&summary.chars().take(180).collect::<String>());
        preview.add_css_class("title");
        heading.append(&preview);
        text.append(&heading);
        if !draft.labels.is_empty() {
            let names = ui::short(&draft.labels.join("  ·  "));
            names.add_css_class("minor");
            text.append(&names);
        }
        let pick = gtk::Button::new();
        press::key(
            &pick,
            &text,
            if selected {
                Style::Primary
            } else {
                Style::Field
            },
        );
        pick.set_hexpand(true);
        row.append(&self.bind(
            pick,
            &draft.summary(),
            true,
            Intent::Job(draft.id, Job::Select),
        ));
        for (icon, hint, enabled, job) in [
            ("go-up-symbolic", "Move earlier", pos > 0, Job::Earlier),
            (
                "go-down-symbolic",
                "Move later",
                pos + 1 < s.count,
                Job::Later,
            ),
            ("document-edit-symbolic", "View or edit", true, Job::Edit),
            (
                "user-trash-symbolic",
                "Remove from queue",
                true,
                Job::Remove,
            ),
        ] {
            let b = self.bind(
                crate::icons::button(icon),
                hint,
                enabled,
                Intent::Job(draft.id, job),
            );
            b.set_valign(gtk::Align::Center);
            row.append(&b);
        }
        self.rows.append(&row);
    }

    pub(super) fn sync(&self, c: &Client) {
        let flow = &c.active.flow;
        let q = flow.queue(&self.thread);
        let index = q.map_or(0, |q| q.index);
        let jobs = q.map_or(&[][..], |q| q.jobs.as_slice());
        let first = index / PAGE * PAGE;
        let last = (first + PAGE).min(jobs.len());
        let s = Snapshot {
            page: jobs[first..last].iter().map(|d| d.id).collect(),
            index,
            count: jobs.len(),
            armed: flow.armed(&self.thread),
            sending: flow.launch.is_some() || flow.pending.is_some() || flow.queued_steer.is_some(),
            editing: flow.editing.is_some(),
            run: c.active.turn.clone().filter(|_| c.flow_busy()),
            can_start: c.ready && c.active.phase == Phase::Idle && c.active.retrying.is_none(),
            can_steer: c.can_steer_queued(),
            blocked: c.blocked(),
        };
        if self.last.borrow().as_ref() == Some(&s) {
            return;
        }
        while let Some(w) = self.rows.first_child() {
            self.rows.remove(&w);
        }
        while let Some(w) = self.footer.first_child() {
            self.footer.remove(&w);
        }
        let (state, note) = if jobs.is_empty() {
            (
                "EMPTY",
                if self.saved.as_ref().is_some_and(|s| !s.texts.is_empty()) {
                    "Load restores the saved copy paused. Check for messages you already sent."
                } else {
                    "Add a message here, or press Ctrl+Enter during a task to queue a follow-up."
                },
            )
        } else if s.sending {
            ("SENDING", "Waiting for delivery confirmation.")
        } else if s.blocked {
            (
                "PAUSED",
                "Usage limit reached. Adjust the limit before continuing.",
            )
        } else if s.armed {
            (
                "ACTIVE",
                "Messages run in order after each successful turn. Stop pauses the queue.",
            )
        } else if s.run.is_some() {
            (
                "PAUSED",
                "Resume runs the queue after this turn succeeds. Steer sends only the selected message.",
            )
        } else {
            (
                "PAUSED",
                if jobs.len() > 1 {
                    "Run one leaves the rest paused. Start sends the selection, then continues in order."
                } else {
                    "Start sends the selected message. Your composer draft stays in place."
                },
            )
        };
        self.tools(&s);
        self.note
            .set_label(self.feedback.take().or(self.issue).unwrap_or(note));
        self.headline
            .set_label(&format!("/   {state}   ·   {}", jobs.len()));
        self.rows.set_sensitive(!s.sending && !s.editing);
        self.footer.set_sensitive(!s.sending && !s.editing);
        for (offset, draft) in jobs[first..last].iter().enumerate() {
            self.row(draft, first + offset, &s);
        }
        if jobs.len() > PAGE {
            for (icon, hint, pos) in [
                (
                    "go-previous-symbolic",
                    "Previous page",
                    first.checked_sub(1),
                ),
                ("go-next-symbolic", "Next page", Some(last)),
            ] {
                let target = pos.and_then(|i| jobs.get(i));
                self.footer.append(&self.bind(
                    crate::icons::button(icon),
                    hint,
                    target.is_some(),
                    Intent::Job(target.map_or(0, |d| d.id), Job::Select),
                ));
            }
        }
        let status = ui::short(&if jobs.is_empty() {
            "No pending messages".into()
        } else {
            format!("SELECTED   {:02} / {:02}", index + 1, jobs.len())
        });
        status.add_css_class("section");
        self.footer.append(&status);
        if let Some(d) = jobs.get(index) {
            if let Some(turn) = &s.run {
                if s.can_steer {
                    self.footer.append(&self.bind(
                        key("STEER NOW", Style::Key),
                        "Send the selected message into this turn",
                        true,
                        Intent::Job(d.id, Job::Steer(turn.clone())),
                    ));
                }
                let (title, hint) = if s.armed {
                    ("PAUSE", "Keep this turn running and hold the queue")
                } else {
                    ("RESUME", "Run in order after this turn succeeds")
                };
                self.footer.append(&self.bind(
                    key(title, Style::Primary),
                    hint,
                    s.armed || !s.blocked,
                    Intent::Arm(turn.clone(), !s.armed),
                ));
            } else if s.can_start {
                if s.count > 1 {
                    self.footer.append(&self.bind(
                        key("RUN ONE", Style::Key),
                        "Send only the selection and leave the rest paused",
                        !s.blocked,
                        Intent::Job(d.id, Job::RunOne),
                    ));
                }
                self.footer.append(&self.bind(
                    key("START", Style::Primary),
                    "Start the selected message and continue the queue",
                    !s.blocked,
                    Intent::Job(d.id, Job::Start),
                ));
            }
        }
        self.last.replace(Some(s));
    }
}

impl Client {
    pub(super) fn open_queue(&mut self) {
        if !self.foreground || self.web.active {
            return;
        }
        if let Some(panel) = &self.active.flow.manager
            && panel.window.is_visible()
        {
            panel.window.present();
            return;
        }
        let Some(thread) = self.active.id.clone() else {
            self.ui
                .message("Start a Codex chat before building a message queue.", false);
            return;
        };
        self.serial += 1;
        let panel = Panel::new(self, self.serial, thread);
        panel.sync(self);
        panel.window.present();
        self.active.flow.manager = Some(panel);
    }
    pub(super) fn manage_queue(&mut self, generation: u64, intent: Intent) {
        let flow = &self.active.flow;
        let Some(panel) = flow.manager.as_ref().filter(|p| p.generation == generation) else {
            return;
        };
        if matches!(intent, Intent::Close) {
            self.active.flow.close_manager();
            return;
        }
        let id = panel.thread.clone();
        if !self.foreground
            || self.web.active
            || self.active.id.as_ref() != Some(&id)
            || !panel.window.is_visible()
            || flow.editing.is_some()
            || flow.launch.is_some()
            || flow.queued_steer.is_some()
            || flow.pending.is_some()
        {
            return;
        }
        match intent {
            Intent::Server => {
                self.active.flow.close_manager();
                self.server_queue_action(super::server_queue::Action::Open);
            }
            Intent::Add => {
                if !flow.armed(&id) {
                    self.serial += 1;
                    super::edit(
                        &panel.window,
                        &self.active.tx,
                        &Draft::plain(self.serial, String::new(), false),
                        true,
                    );
                    self.active.flow.editing = Some(self.serial);
                }
            }
            Intent::Load | Intent::AskSave | Intent::AskErase | Intent::Write(_) => {
                if let Err(e) = self.manage_copy(&id, intent)
                    && let Some(panel) = &self.active.flow.manager
                {
                    panel.note.set_label(e);
                }
            }
            Intent::Arm(turn, armed) => {
                if flow.queued(&id)
                    && self.flow_busy()
                    && self.active.turn.as_ref() == Some(&turn)
                    && (!armed || !self.blocked())
                {
                    self.active.flow.armed = armed.then_some(id);
                }
            }
            Intent::Job(key, job) => {
                let Some(q) = self.active.flow.queues.get_mut(&id) else {
                    return;
                };
                let Some(i) = q.jobs.iter().position(|d| d.id == key) else {
                    return;
                };
                q.index = i;
                let action = match job {
                    Job::Select => return,
                    Job::Earlier => Action::Earlier,
                    Job::Later => Action::Later,
                    Job::Edit => Action::Edit,
                    Job::Remove => Action::Remove,
                    Job::Start => Action::Start,
                    Job::RunOne => {
                        self.active.flow.close_manager();
                        self.flow_start(key, false);
                        return;
                    }
                    Job::Steer(turn) => Action::SteerQueued(key, turn),
                };
                if matches!(action, Action::Start | Action::SteerQueued(..)) {
                    // Let the normal checked dispatch report attachment errors
                    // or unconfirmed deliveries directly in the chat.
                    self.active.flow.close_manager();
                }
                self.flow_action(action);
            }
            Intent::Close => {}
        }
    }

    fn manage_copy(&mut self, thread: &str, intent: Intent) -> Result<(), &'static str> {
        let other = self.other_queue_bytes();
        let flow = &mut self.active.flow;
        let Some(panel) = flow.manager.as_ref() else {
            return Ok(());
        };
        let Some(saved) = panel.saved.as_ref() else {
            return Err(panel
                .issue
                .unwrap_or("Saving a queue needs a verified ChatGPT account and workspace."));
        };
        match intent {
            Intent::Load => {
                if saved.texts.is_empty() {
                    return Err("No saved copy for this chat.");
                }
                saved.current()?;
                let texts = saved.texts.clone();
                flow.restore_copy(thread, &texts, &mut self.serial, other)?;
            }
            Intent::AskErase if !saved.texts.is_empty() => panel.confirm(vec![]),
            Intent::AskSave if !flow.armed(thread) => {
                if let Some(q) = flow.queue(thread) {
                    panel.confirm(saved::capture(q)?);
                }
            }
            Intent::AskSave => return Err("Pause the queue before saving a copy."),
            Intent::Write(texts) => {
                if !texts.is_empty()
                    && (flow.armed(thread)
                        || flow
                            .queue(thread)
                            .is_none_or(|q| saved::capture(q).as_ref() != Ok(&texts)))
                {
                    return Err("The queue changed. Check the messages and save again.");
                }
                let panel = flow.manager.as_mut().unwrap();
                let saved = panel.saved.as_mut().unwrap();
                saved.replace(texts)?;
                panel.last.take();
                panel.feedback.set(Some(if saved.texts.is_empty() {
                    "Saved copy erased."
                } else {
                    "Copy saved on this device. It stays unchanged after you send messages."
                }));
            }
            _ => {}
        }
        Ok(())
    }
}
