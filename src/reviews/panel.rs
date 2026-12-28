use super::{Action, Review, WINDOW, history::Decision};
use crate::{
    Client, Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Request(u64),
    History(u64),
}

struct Line {
    key: Key,
    status: &'static str,
    title: &'static str,
    details: String,
    time: String,
    automatic: bool,
    retry: bool,
    turn: bool,
    created: Option<Instant>,
}

impl Line {
    fn request(r: &Review) -> Self {
        Self {
            key: Key::Request(r.serial),
            status: if r.late { "Deferred" } else { "Waiting" },
            title: r.title,
            details: r.detail.replace('\0', "�"),
            time: String::new(),
            automatic: false,
            retry: r.late,
            turn: r.yes["scope"] == "turn",
            created: (!r.late).then_some(r.created),
        }
    }
    fn past(r: &Decision) -> Self {
        Self {
            key: Key::History(r.serial),
            status: r.status,
            title: r.title,
            details: r.details.clone(),
            time: r.time.clone(),
            automatic: r.automatic(),
            retry: false,
            turn: false,
            created: None,
        }
    }
}

pub(super) struct Panel {
    pub window: glib::WeakRef<gtk::Window>,
    tx: Sender,
    rows: RefCell<Vec<Line>>,
    selected: Cell<Option<Key>>,
    list: gtk::Box,
    detail: gtk::Box,
    filter: gtk::DropDown,
    note: gtk::Label,
    buttons: gtk::Box,
    can_decide: Cell<bool>,
}

impl Client {
    pub fn show_approvals(&mut self) {
        if !self.visible_page() || self.web.active {
            return;
        }
        if let Some(panel) = self.decisions.panel.upgrade()
            && let Some(window) = panel.window.upgrade()
        {
            if panel.tx.page == self.active.tx.page {
                window.present();
                return;
            }
            window.close();
        }
        let (window, p) = Panel::build(self);
        self.decisions.panel = Rc::downgrade(&p);
        self.refresh_approvals();
        window.present();
    }

    pub fn refresh_approvals(&self) {
        if !self.visible_page() || self.web.active {
            return;
        }
        let Some(p) = self.decisions.panel.upgrade() else {
            return;
        };
        if p.tx.page != self.active.tx.page || p.window.upgrade().is_none() {
            return;
        }
        let reviews = &self.active.reviews.entries;
        let mut lines: Vec<Line> = reviews
            .iter()
            .filter(|r| !r.late)
            .chain(reviews.iter().filter(|r| r.late))
            .map(Line::request)
            .collect();
        lines.extend(
            self.decisions
                .recent
                .iter()
                .filter(|r| self.active.id.as_deref() == Some(r.thread.as_str()))
                .map(Line::past),
        );
        p.can_decide.set(
            self.ready
                && !self.active.incoming
                && matches!(
                    self.active.phase,
                    crate::Phase::Running | crate::Phase::Idle
                ),
        );
        p.rows.replace(lines);
        p.rebuild();
    }
}
fn clear(b: &gtk::Box) {
    while let Some(row) = b.first_child() {
        b.remove(&row);
    }
}

fn text(s: &str, style: &str) -> gtk::Label {
    let v = ui::label(s, style);
    v.set_wrap(true);
    v.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    v.set_max_width_chars(40);
    v.set_selectable(true);
    v
}

fn content(child: &gtk::Box) -> gtk::Overlay {
    child.set_margin_top(12);
    child.set_margin_bottom(12);
    child.set_margin_start(12);
    child.set_margin_end(15);
    let scroll = gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let plate = press::plate(&scroll, child, Style::Panel);
    plate.set_vexpand(true);
    plate
}

impl Panel {
    fn build(c: &Client) -> (gtk::Window, Rc<Self>) {
        let w = gtk::Window::builder()
            .title("Approvals")
            .modal(true)
            .transient_for(&c.ui.window)
            .destroy_with_parent(true)
            .default_width(724)
            .default_height(420)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(14);
        body.set_margin_end(14);
        body.set_margin_top(12);
        body.set_margin_bottom(12);
        let head = gtk::Box::new(H, 10);
        head.append(&ui::label("APPROVALS  /", "section"));
        let name = ui::short(&c.ui.title.text());
        name.set_single_line_mode(true);
        head.append(&name);
        let filter =
            gtk::DropDown::from_strings(&["All", "Waiting", "Deferred", "Auto review", "Denied"]);
        filter.update_property(&[gtk::accessible::Property::Label("Filter decisions")]);
        head.append(&filter);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close approvals  ·  Esc"));
        head.append(&close);
        body.append(&head);
        let columns = gtk::Box::new(H, 10);
        let list = gtk::Box::new(V, 4);
        let left = content(&list);
        left.set_size_request(252, -1);
        columns.append(&left);
        let detail = gtk::Box::new(V, 10);
        let right = content(&detail);
        right.set_hexpand(true);
        columns.append(&right);
        body.append(&columns);
        let foot = gtk::Box::new(H, 10);
        let note = ui::short("");
        note.add_css_class("minor");
        foot.append(&note);
        let buttons = gtk::Box::new(H, 7);
        foot.append(&buttons);
        foot.set_size_request(-1, 34);
        body.append(&foot);
        w.set_child(Some(&body));
        let p = Rc::new(Self {
            window: w.downgrade(),
            tx: c.active.tx.clone(),
            rows: RefCell::new(Vec::new()),
            selected: Cell::new(None),
            list,
            detail,
            filter,
            note,
            buttons,
            can_decide: Cell::new(false),
        });
        let weak = Rc::downgrade(&p);
        p.filter.connect_selected_notify(move |_| {
            if let Some(p) = weak.upgrade() {
                p.selected.set(None);
                p.rebuild();
            }
        });
        let weak = w.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = w.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gdk::Key::Escape | gdk::Key::F7) {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        w.add_controller(keys);
        let weak = Rc::downgrade(&p);
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(p) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            p.tick();
            glib::ControlFlow::Continue
        });
        let hold = p.clone();
        w.connect_close_request(move |_| {
            hold.window.set(None);
            glib::Propagation::Proceed
        });
        (w, p)
    }
    fn tick(&self) {
        let rows = self.rows.borrow();
        let current = rows.iter().find(|r| Some(r.key) == self.selected.get());
        if let Some(start) = current.and_then(|r| r.created) {
            let left = WINDOW.saturating_sub(start.elapsed()).as_secs_f32().ceil() as u32;
            self.note.set_text(&format!("Skip and continue in {left}s"));
            self.buttons
                .set_sensitive(left > 0 && self.can_decide.get());
        }
    }
    fn rebuild(self: &Rc<Self>) {
        let filter = self.filter.selected();
        let rows = self.rows.borrow();
        let shown = rows.iter().filter(|r| match filter {
            1 => r.created.is_some(),
            2 => r.retry,
            3 => r.automatic,
            4 => r.status == "Denied",
            _ => true,
        });
        let prev = self.selected.get();
        let mut selected = None;
        let mut choices = vec![];
        if self.list.focus_child().is_some() {
            self.filter.grab_focus();
        }
        clear(&self.list);
        for line in shown {
            let key = line.key;
            let button = gtk::Button::new();
            button.add_css_class("task-entry");
            if line.retry || line.created.is_some() {
                button.add_css_class("task-waiting");
            }
            let row = gtk::Box::new(V, 5);
            let meta = gtk::Box::new(H, 4);
            let label = ui::short(line.status);
            label.add_css_class(
                if matches!(line.status, "Denied" | "Declined" | "Timed out") {
                    "error"
                } else {
                    "section"
                },
            );
            meta.append(&label);
            meta.append(&ui::label(&line.time, "minor"));
            row.append(&meta);
            let name = ui::short(line.title);
            if line.automatic {
                name.set_text(&format!("Auto · {}", line.title));
            }
            row.append(&name);
            button.set_child(Some(&row));
            button.update_property(&[gtk::accessible::Property::Label(&format!(
                "{} · {}",
                line.status, line.title
            ))]);
            self.list.append(&button);
            choices.push((key, button.clone()));
            if prev == Some(key) || prev.is_none() && selected.is_none() {
                selected = Some(key);
            }
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |b| {
                if let Some(p) = weak.upgrade() {
                    let mut child = p.list.first_child();
                    while let Some(other) = child {
                        other.remove_css_class("review-selection");
                        child = other.next_sibling();
                    }
                    b.add_css_class("review-selection");
                    p.show(Some(key));
                }
            });
        }
        let empty = choices.is_empty();
        for (k, b) in choices {
            if Some(k) == selected {
                b.add_css_class("review-selection");
            }
        }
        if empty {
            self.list.append(&text("No matching requests", "minor"));
        }
        // Don't replace a disappearing Allow button with another request.
        // A fresh user selection is required after expiry or resolution.
        if prev.is_some() && selected.is_none() {
            self.show(None);
            self.selected.set(prev);
        } else {
            self.show(selected);
        }
    }
    fn show(&self, key: Option<Key>) {
        if self.buttons.focus_child().is_some() || self.detail.focus_child().is_some() {
            self.filter.grab_focus();
        }
        clear(&self.detail);
        clear(&self.buttons);
        self.selected.set(key);
        self.note
            .set_text("Recent decisions in this window  ·  Esc to close");
        let rows = self.rows.borrow();
        let Some(line) = rows.iter().find(|r| Some(r.key) == key) else {
            self.detail
                .append(&text("Choose a request to see details.", "title"));
            self.detail.append(&text("Waiting requests move to Deferred after 30 seconds. Auto review shows decisions reported by Codex.", "minor"));
            return;
        };
        let category = if line.automatic {
            "AUTO REVIEW"
        } else {
            "REQUEST"
        };
        self.detail.append(&text(
            &format!("{category}   /   {}", line.status),
            "section",
        ));
        self.detail.append(&text(line.title, "title"));
        if !line.details.is_empty() {
            self.detail.append(&text(&line.details, "review-detail"));
        }
        let Key::Request(serial) = line.key else {
            self.detail.append(&text(
                "A decision records permission only. Check the conversation for the result.",
                "minor",
            ));
            return;
        };
        if !self.can_decide.get() {
            self.note.set_text("Waiting for the local chat to be ready");
            return;
        }
        let action = |label: &str, action: Action, style: Style| {
            let b = gtk::Button::new();
            press::key(&b, &ui::label(label, "action"), style);
            let tx = self.tx.clone();
            b.connect_clicked(move |_| emit(&tx, Event::Review(serial, action)));
            self.buttons.append(&b);
        };
        self.buttons.set_sensitive(true);
        if line.retry {
            self.note.set_text("A retry can start a follow-up");
            self.detail.append(&text("Codex already skipped this request. Approve retry asks for another attempt in this chat. The same permission checks apply.", "minor"));
            action("Dismiss", Action::Decline, Style::Key);
            action("Approve retry", Action::Allow, Style::Danger);
        } else {
            self.tick();
            action("Later", Action::Defer, Style::Key);
            action("Decline", Action::Decline, Style::Key);
            action(
                if line.turn {
                    "Allow for turn"
                } else {
                    "Allow once"
                },
                Action::Allow,
                Style::Danger,
            );
        }
    }
}
