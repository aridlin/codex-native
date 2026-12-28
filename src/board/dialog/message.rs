//! An independent plain-text editor for one exact running turn. Its draft
//! can still be selected and copied if the turn ends while typing.
use super::{
    Action, Cell, Delivery, H, Inner, Panel, Rc, RefCell, Style, Target, V, gdk, glib, press, ui,
};
use gtk::prelude::*;

pub(super) struct Editor {
    pub root: gtk::Box,
    recipient: gtk::Label,
    input: gtk::TextView,
    cancel: gtk::Button,
    queue: gtk::Button,
    steer: gtk::Button,
    selected: RefCell<Option<Target>>,
    submitting: Cell<bool>,
    delivery: Cell<Option<u64>>,
}

impl Editor {
    pub fn new() -> Self {
        let root = gtk::Box::new(V, 6);
        root.set_visible(false);
        let heading = gtk::Box::new(H, 10);
        heading.add_css_class("task-recipient");
        heading.append(&ui::label("MESSAGE  /", "section"));
        let recipient = ui::short("");
        recipient.add_css_class("title");
        heading.append(&recipient);
        root.append(&heading);
        let input = gtk::TextView::builder()
            .accepts_tab(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(5)
            .bottom_margin(5)
            .left_margin(9)
            .right_margin(9)
            .build();
        input.add_css_class("prompt");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&input)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(69)
            .build();
        root.append(&press::plate(&scroll, &input, Style::Field));
        let actions = gtk::Box::new(H, 7);
        let hint = ui::short("Text only  ·  Shift Enter for a new line");
        hint.add_css_class("minor");
        hint.add_css_class("task-footnote");
        actions.append(&hint);
        let cancel = gtk::Button::with_label("Cancel");
        let queue = gtk::Button::new();
        let steer = gtk::Button::new();
        press::key(&queue, &ui::label("QUEUE", "action"), Style::Key);
        press::key(&steer, &ui::label("STEER", "action"), Style::Primary);
        queue.set_tooltip_text(Some("Add to this chat’s queue  ·  Ctrl Enter"));
        steer.set_tooltip_text(Some("Send now to this turn  ·  Enter"));
        actions.append(&cancel);
        actions.append(&queue);
        actions.append(&steer);
        root.append(&actions);
        Self {
            root,
            recipient,
            input,
            cancel,
            queue,
            steer,
            selected: RefCell::default(),
            submitting: Cell::new(false),
            delivery: Cell::new(None),
        }
    }
    pub fn active(&self) -> bool {
        self.selected.borrow().is_some()
    }
}

pub(super) fn connect(p: &Rc<Inner>) {
    let weak = Rc::downgrade(p);
    p.message.cancel.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            p.cancel_message();
        }
    });
    let weak = Rc::downgrade(p);
    p.message.input.buffer().connect_changed(move |_| {
        if let Some(p) = weak.upgrade() {
            p.update_message();
        }
    });
    for (button, queue) in [(&p.message.steer, false), (&p.message.queue, true)] {
        let weak = Rc::downgrade(p);
        button.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.submit_message(queue);
            }
        });
    }
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(p);
    keys.connect_key_pressed(move |_, key, _, mods| {
        if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
            && !mods.intersects(
                gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            )
            && let Some(p) = weak.upgrade()
        {
            p.submit_message(mods.contains(gdk::ModifierType::CONTROL_MASK));
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    p.message.input.add_controller(keys);
}

impl Inner {
    pub(super) fn begin_message(&self, target: Target, title: &str) {
        if self.message.active() {
            return;
        }
        self.reset();
        self.message.recipient.set_label(title);
        self.message.recipient.set_tooltip_text(Some(title));
        self.message.selected.replace(Some(target));
        self.editing_message(true);
        self.update_message();
        self.message.input.grab_focus();
    }

    fn editing_message(&self, active: bool) {
        self.search.set_sensitive(!active);
        for b in &self.filters {
            b.set_sensitive(!active);
        }
        self.rows.set_sensitive(!active);
        self.message.root.set_visible(active);
    }

    pub(super) fn cancel_message(&self) {
        if self.message.submitting.get() {
            return;
        }
        self.message.selected.take();
        self.message.input.buffer().set_text("");
        self.editing_message(false);
        self.note.set_label(super::NOTE);
        self.search.grab_focus();
    }

    pub(super) fn update_message(&self) {
        let m = &self.message;
        let selected = m.selected.borrow();
        let Some(target) = selected.as_ref() else {
            return;
        };
        let items = self.items.borrow();
        let current = items.as_ref().and_then(|rows| {
            rows.iter()
                .find(|r| r.message && r.target.as_ref() == Some(target))
        });
        let waiting = current.is_some_and(|r| r.activity.waiting());
        let enabled = current.is_some_and(|r| !r.activity.sending)
            && !m.submitting.get()
            && m.input.buffer().char_count() != 0;
        m.queue.set_sensitive(enabled);
        m.steer.set_sensitive(enabled && !waiting);
        self.note.set_label(if current.is_none() {
            "Turn changed. Copy your text before closing. Nothing was sent."
        } else if current.is_some_and(|r| r.activity.sending) {
            "Waiting for Codex to confirm the previous message…"
        } else if waiting {
            "A decision is waiting. Open the chat or queue a follow-up."
        } else if current.is_some_and(|r| r.activity.paused) {
            "Enter steers this turn. Ctrl Enter adds to the paused queue."
        } else {
            "Enter steers this turn. Ctrl Enter queues a follow-up."
        });
    }

    fn submit_message(&self, queue: bool) {
        let m = &self.message;
        let Some(target) = m.selected.borrow().clone() else {
            return;
        };
        let button = if queue { &m.queue } else { &m.steer };
        if !button.is_sensitive() || m.submitting.replace(true) {
            return;
        }
        self.send(Action::Message(
            self.generation,
            target,
            ui::content(&m.input),
            queue,
        ));
    }
}

impl Panel {
    pub(crate) fn submitting(&self, target: &Target) -> bool {
        let m = &self.0.message;
        m.submitting.get() && m.selected.borrow().as_ref() == Some(target)
    }
    pub(crate) fn submitted(&self, result: Result<Delivery, &'static str>) {
        let p = &self.0;
        p.message.submitting.set(false);
        let outcome = match result {
            Err(why) => {
                p.update_message();
                p.note.set_label(why);
                p.message.input.grab_focus();
                return;
            }
            Ok(outcome) => outcome,
        };
        p.cancel_message();
        p.message.delivery.set(None);
        p.note.set_label(match outcome {
            Delivery::Queued(true) => "Queued. Runs after this turn succeeds.",
            Delivery::Queued(false) => "Added to the paused queue.",
            Delivery::Sending(token) => {
                p.message.delivery.set(Some(token));
                "Waiting for Codex to confirm delivery…"
            }
        });
    }
    pub(crate) fn delivered(&self, token: u64, ok: bool) {
        let p = &self.0;
        if p.message.delivery.get() == Some(token) {
            p.message.delivery.set(None);
            if !p.message.active() && !p.confirm.is_visible() {
                p.note.set_label(if ok {
                    "Message delivered to the running turn."
                } else {
                    "Unconfirmed. Queue paused. Check the chat before retrying."
                });
            }
        }
    }
}
