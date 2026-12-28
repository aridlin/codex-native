mod message;
use super::{Action, Delivery, Row, Target};
use crate::{
    Client, Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::glib;
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) struct Panel(Rc<Inner>);
struct Inner {
    window: gtk::Window,
    tx: Sender,
    generation: u64,
    rows: gtk::Box,
    items: RefCell<Option<Vec<Row>>>,
    filters: Vec<gtk::ToggleButton>,
    filter: Cell<usize>,
    search: gtk::Entry,
    first: RefCell<Option<(bool, String)>>,
    confirm: gtk::Box,
    caption: gtk::Label,
    pending: RefCell<Option<Target>>,
    message: message::Editor,
    note: gtk::Label,
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.0.window.destroy();
    }
}
const FILTERS: [&str; 4] = ["All", "Needs you", "Active", "Unread"];
const NOTE: &str = "Open chats and unread results in the loaded history";
impl Panel {
    pub fn open(c: &Client, generation: u64) -> Self {
        let tx = c.active.tx.clone();
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Tasks")
            .default_width(670)
            .default_height(452)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(29);
        let head = gtk::Box::new(H, 12);
        head.append(&ui::label("TASKS    /", "section"));
        let search = gtk::Entry::builder()
            .placeholder_text("Find by title, model or status")
            .hexpand(true)
            .build();
        search.add_css_class("task-search");
        head.append(&search);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);
        let bar = gtk::Box::new(H, 6);
        bar.set_homogeneous(true);
        let filters: Vec<_> = FILTERS
            .iter()
            .map(|name| {
                let b = gtk::ToggleButton::with_label(name);
                b.add_css_class("task-filter");
                bar.append(&b);
                b
            })
            .collect();
        for b in &filters[1..] {
            b.set_group(Some(&filters[0]));
        }
        filters[0].set_active(true);
        body.append(&bar);
        let rows = gtk::Box::new(V, 5);
        rows.set_margin_end(7);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(176)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        body.append(&scroll);
        let confirm = gtk::Box::new(H, 8);
        let caption = ui::short("");
        caption.add_css_class("title");
        confirm.append(&caption);
        let cancel = gtk::Button::with_label("Cancel");
        let stop = gtk::Button::with_label("Stop turn");
        stop.add_css_class("task-interrupt");
        confirm.append(&cancel);
        confirm.append(&stop);
        confirm.set_visible(false);
        body.append(&confirm);
        let message = message::Editor::new();
        body.append(&message.root);
        let note = ui::short(NOTE);
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        note.set_halign(gtk::Align::Start);
        note.set_width_chars(1);
        note.set_max_width_chars(71);
        caption.add_css_class("task-footnote");
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let p = Rc::new(Inner {
            window,
            tx,
            generation,
            rows,
            items: RefCell::default(),
            filters,
            filter: Cell::new(0),
            search,
            first: RefCell::default(),
            confirm,
            caption,
            pending: RefCell::default(),
            message,
            note,
        });
        message::connect(&p);
        let weak = Rc::downgrade(&p);
        cancel.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.reset();
                p.search.grab_focus();
            }
        });
        let weak = Rc::downgrade(&p);
        stop.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                let target = p.pending.take();
                p.reset();
                if let Some(target) = target {
                    p.send(Action::Interrupt(generation, target));
                }
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.reset();
                p.render();
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_activate(move |_| {
            if let Some(p) = weak.upgrade()
                && let Some((web, id)) = p.first.borrow().as_ref()
            {
                p.send(Action::Visit(generation, *web, id.clone()));
            }
        });
        for (i, b) in p.filters.iter().enumerate() {
            let weak = Rc::downgrade(&p);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(p) = weak.upgrade()
                {
                    p.filter.set(i);
                    p.reset();
                    p.render();
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&p);
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(p) = weak.upgrade()
            {
                if p.message.active() {
                    p.cancel_message();
                } else if p.confirm.is_visible() {
                    p.reset();
                    p.search.grab_focus();
                } else {
                    p.window.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        p.window.add_controller(keys);
        let sender = p.tx.clone();
        p.window.connect_close_request(move |_| {
            emit(&sender, Event::Board(Action::Close(generation)));
            glib::Propagation::Proceed
        });
        p.window.present();
        p.search.grab_focus();
        Self(p)
    }
    pub fn sync(&self, rows: Vec<Row>) {
        let p = &self.0;
        if p.items.borrow().as_ref() == Some(&rows) {
            return;
        }
        if p.pending
            .borrow()
            .as_ref()
            .is_some_and(|target| !rows.iter().any(|r| r.target.as_ref() == Some(target)))
        {
            p.reset();
            p.note
                .set_text("That turn ended or changed. Nothing was stopped.");
        }
        for (i, b) in p.filters.iter().enumerate() {
            let count = rows.iter().filter(|r| r.matches(i, "")).count();
            b.set_label(&format!("{}  {count}", FILTERS[i]));
        }
        p.items.replace(Some(rows));
        p.render();
        p.update_message();
    }
}
impl Inner {
    fn send(&self, action: Action) {
        emit(&self.tx, Event::Board(action));
    }
    fn reset(&self) {
        self.pending.take();
        self.confirm.set_visible(false);
        self.note.set_text(NOTE);
    }
    fn render(self: &Rc<Self>) {
        while let Some(w) = self.rows.first_child() {
            self.rows.remove(&w);
        }
        self.first.take();
        let query = self.search.text().trim().to_lowercase();
        let items = self.items.borrow();
        let Some(items) = items.as_ref() else { return };
        let mut visible = 0;
        for row in items
            .iter()
            .filter(|r| r.matches(self.filter.get(), &query))
        {
            if visible == 0 {
                self.first.replace(Some((row.web, row.id.clone())));
            }
            visible += 1;
            // Keep a long scrollback of unread chats cheap to search.
            if visible > 100 {
                break;
            }
            self.render_row(row);
        }
        if visible == 0 {
            let text = if !query.is_empty() {
                "No matching tasks"
            } else {
                [
                    "No open tasks or unread results",
                    "Nothing waiting for you",
                    "No active tasks",
                    "No unread results",
                ][self.filter.get()]
            };
            let blank = ui::label(text, "minor");
            blank.set_margin_top(18);
            self.rows.append(&blank);
        } else if visible > 100 {
            self.rows.append(&ui::label(
                "Showing 100 results. Type to narrow the list.",
                "minor",
            ));
        }
    }
    fn render_row(self: &Rc<Self>, row: &Row) {
        let line = gtk::Box::new(H, 7);
        let open = gtk::Button::new();
        open.add_css_class("task-entry");
        if row.unread {
            open.add_css_class("unread-task");
        } else if row.activity.needs_input() {
            open.add_css_class("task-waiting");
        }
        let inside = gtk::Box::new(H, 10);
        let badge = ui::label(row.stage, "section");
        badge.set_width_chars(10);
        inside.append(&badge);
        let names = gtk::Box::new(V, 3);
        let name = ui::short(&row.name);
        name.add_css_class("title");
        let details = ui::short(&row.details);
        details.add_css_class("minor");
        names.append(&name);
        names.append(&details);
        inside.append(&names);
        open.set_child(Some(&inside));
        open.set_hexpand(true);
        open.set_tooltip_text(Some(&format!("Open {}\n{}", row.name, row.details)));
        let (id, web, g, sender) = (row.id.clone(), row.web, self.generation, self.tx.clone());
        open.connect_clicked(move |_| {
            emit(&sender, Event::Board(Action::Visit(g, web, id.clone())))
        });
        line.append(&open);
        if let Some(target) = row.target.clone() {
            if row.message {
                let button = gtk::Button::with_label(if row.activity.sending {
                    "Sending"
                } else {
                    "Message"
                });
                button.set_sensitive(!row.activity.sending);
                button.add_css_class("task-contact");
                button.set_valign(gtk::Align::Center);
                button.set_tooltip_text(Some("Steer this turn or queue a follow-up"));
                let weak = Rc::downgrade(self);
                let contact = target.clone();
                let title = row.name.clone();
                button.connect_clicked(move |_| {
                    if let Some(p) = weak.upgrade() {
                        p.begin_message(contact.clone(), &title);
                    }
                });
                line.append(&button);
            }
            let stop = gtk::Button::with_label("Stop");
            stop.add_css_class("task-interrupt");
            stop.set_valign(gtk::Align::Center);
            let name = format!("Stop ‘{}’?", row.name);
            stop.set_tooltip_text(Some(&name));
            let weak = Rc::downgrade(self);
            stop.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.pending.replace(Some(target.clone()));
                    p.caption.set_text(&name);
                    p.caption.set_tooltip_text(Some(&name));
                    p.confirm.set_visible(true);
                    p.note
                        .set_text("Stops this turn and pauses its queued follow-ups.");
                }
            });
            line.append(&stop);
        }
        self.rows.append(&line);
    }
}
