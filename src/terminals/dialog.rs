use super::{Action, Page, Terminal};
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

pub(super) struct Dialog {
    pub window: gtk::Window,
    pub generation: u64,
    tx: Sender,
    rows: gtk::Box,
    scroll: gtk::ScrolledWindow,
    note: gtk::Label,
    count: gtk::Label,
    prev: gtk::Button,
    next: gtk::Button,
    refresh: gtk::Button,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        self.window.close();
    }
}

fn key(text: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}

fn trigger(button: &gtk::Button, tx: &Sender, action: Action) {
    let t = tx.clone();
    button.connect_clicked(move |_| emit(&t, Event::Terminals(action)));
}

fn lines(text: &str, class: &str) -> gtk::Label {
    let label = ui::label(text, class);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_hexpand(true);
    label.set_selectable(true);
    label
}

fn row(tx: &Sender, stop: Action, terminal: &Terminal) -> gtk::Overlay {
    let body = gtk::Box::new(V, 5);
    body.set_margin_start(14);
    body.set_margin_end(30);
    body.set_margin_top(10);
    body.set_margin_bottom(13);
    let command = gtk::Box::new(H, 9);
    let prompt = ui::label("›_", "section");
    prompt.set_valign(gtk::Align::Start);
    command.append(&prompt);
    command.append(&lines(&terminal.id.command, "title"));
    body.append(&command);
    let folder = gtk::Box::new(H, 9);
    folder.append(&icons::icon("folder-symbolic"));
    folder.append(&lines(&terminal.id.cwd, "minor"));
    body.append(&folder);

    // Keep the command visible and put Cancel where a second click lands.
    let controls = gtk::Stack::new();
    let summary = gtk::Box::new(H, 8);
    summary.append(&lines(&terminal.stats, "section"));
    let ask = key("STOP…", Style::Danger);
    summary.append(&ask);
    controls.add_named(&summary, Some("summary"));
    let confirm = gtk::Box::new(H, 8);
    confirm.append(&lines(
        "Stop this command? Unsaved work may be lost.",
        "error",
    ));
    let yes = key("STOP", Style::Danger);
    trigger(&yes, tx, stop);
    confirm.append(&yes);
    let cancel = key("CANCEL", Style::Key);
    confirm.append(&cancel);
    controls.add_named(&confirm, Some("confirm"));
    let stack = controls.downgrade();
    let back = cancel.downgrade();
    ask.connect_clicked(move |_| {
        if let (Some(s), Some(c)) = (stack.upgrade(), back.upgrade()) {
            s.set_visible_child_name("confirm");
            c.grab_focus();
        }
    });
    let stack = controls.downgrade();
    let back = ask.downgrade();
    cancel.connect_clicked(move |_| {
        if let (Some(s), Some(c)) = (stack.upgrade(), back.upgrade()) {
            s.set_visible_child_name("summary");
            c.grab_focus();
        }
    });
    body.append(&controls);
    press::plate(&body, &body, Style::Panel)
}

impl Dialog {
    pub fn new(c: &Client, generation: u64) -> Self {
        let tx = c.active.tx.clone();
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .title("Background terminals")
            .modal(true)
            .destroy_with_parent(true)
            .default_width(644)
            .default_height(436)
            .build();
        let body = gtk::Box::new(V, 8);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(10);
        body.set_margin_bottom(34);
        let top = gtk::Box::new(H, 12);
        top.append(&ui::label("BACKGROUND TERMINALS", "section"));
        let title = ui::short(&c.ui.title.text());
        title.add_css_class("minor");
        title.set_xalign(1.);
        top.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        top.append(&close);
        body.append(&top);

        let rows = gtk::Box::new(V, 8);
        rows.set_margin_end(7);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&rows)
            .vexpand(true)
            .min_content_height(128)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        body.append(&scroll);
        let note = lines("", "minor");
        note.set_lines(3);
        note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        body.append(&note);
        let controls = gtk::Box::new(H, 8);
        let count = ui::short("");
        count.add_css_class("section");
        controls.append(&count);
        let prev = key("PREV", Style::Key);
        let next = key("NEXT", Style::Key);
        let refresh = key("REFRESH", Style::Primary);
        trigger(&prev, &tx, Action::Previous(generation));
        trigger(&next, &tx, Action::Next(generation));
        trigger(&refresh, &tx, Action::Refresh(generation));
        controls.append(&prev);
        controls.append(&next);
        controls.append(&refresh);
        body.append(&controls);
        let keys = gtk::EventControllerKey::new();
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        close.grab_focus();
        let t = tx.clone();
        window.connect_hide(move |_| emit(&t, Event::Terminals(Action::Closed(generation))));
        window.present();
        Self {
            window,
            generation,
            tx,
            rows,
            scroll,
            note,
            count,
            prev,
            next,
            refresh,
        }
    }

    pub fn loading(&self, text: &str) {
        self.rows.set_sensitive(false);
        self.prev.set_sensitive(false);
        self.next.set_sensitive(false);
        self.refresh.set_sensitive(false);
        self.note.remove_css_class("error");
        self.note.set_text(text);
    }

    pub fn render(&self, page: &Page, depth: usize, note: &str, failure: bool, serial: u64) {
        while let Some(w) = self.rows.first_child() {
            self.rows.remove(&w);
        }
        let n = page.rows.len();
        if n == 0 {
            let text = if failure {
                "Couldn’t load the terminal list"
            } else if depth > 0 {
                "No more background terminals"
            } else {
                "No background terminals in this chat"
            };
            let empty = gtk::Box::new(V, 8);
            empty.set_valign(gtk::Align::Center);
            empty.set_halign(gtk::Align::Center);
            empty.set_vexpand(true);
            empty.append(&ui::label("›_", "section"));
            empty.append(&lines(text, "title"));
            if depth == 0 && !failure {
                empty.append(&lines(
                    "Commands still running in this Codex session appear here.",
                    "minor",
                ));
            }
            self.rows.append(&empty);
        }
        for (i, t) in page.rows.iter().enumerate() {
            self.rows.append(&row(&self.tx, Action::Stop(serial, i), t));
        }
        self.rows.set_sensitive(true);
        self.scroll.vadjustment().set_value(0.);
        self.prev.set_sensitive(depth > 0);
        self.next.set_sensitive(page.next.is_some());
        self.refresh.set_sensitive(true);
        let paged = depth > 0 || page.next.is_some();
        self.prev.set_visible(paged);
        self.next.set_visible(paged);
        let page_label = if paged {
            format!("PAGE {}   /   ", depth + 1)
        } else {
            String::new()
        };
        self.count.set_text(&if failure {
            String::new()
        } else {
            format!("{page_label}{n} RUNNING")
        });
        if failure {
            self.note.add_css_class("error");
        }
        self.note.set_text(if note.is_empty() {
            "Refresh to check for changes."
        } else {
            note
        });
    }
}
