//! Keyboard-first action picker, independent of the composer and its slash popover.
mod catalog;

use crate::{
    Client, commands, emit, icons,
    press::{self, Style},
    ui,
};
use catalog::{Item, Target};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::{cell::RefCell, rc::Rc};

struct Picker {
    window: glib::WeakRef<gtk::Window>,
    entry: gtk::Entry,
    keys: gtk::ToggleButton,
    count: gtk::Label,
    note: gtk::Label,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    web: bool,
    rows: RefCell<Vec<&'static Item>>,
    open: Box<dyn Fn(&Target)>,
}

impl Picker {
    fn filter(&self) {
        let keys = self.keys.is_active();
        let hits = catalog::find(&self.entry.text(), self.web, keys);
        self.list.remove_all();
        self.count.set_text(&format!("{:02}", hits.len()));
        self.note.set_text(if keys {
            "Keyboard reference    ·    Ctrl Tab for actions    ·    Esc to close"
        } else {
            "↑ ↓  Select     Enter  Open     Ctrl Tab  Shortcuts     Esc  Close"
        });
        if hits.is_empty() {
            let row = gtk::ListBoxRow::builder()
                .selectable(false)
                .activatable(false)
                .child(&ui::label(
                    if keys {
                        "No matching shortcuts."
                    } else {
                        "No matching actions. Try another word or check Shortcuts."
                    },
                    "minor",
                ))
                .build();
            self.list.append(&row);
        }
        for item in &hits {
            let line = gtk::Box::new(H, 10);
            let title = ui::short(item.title);
            title.set_tooltip_text(Some(item.title));
            line.append(&title);
            if !item.slash.is_empty() {
                line.append(&ui::label(item.slash, "muted"));
            }
            if !item.keys.is_empty() {
                let chord = ui::label(item.keys, "");
                chord.set_width_chars(13);
                chord.set_xalign(1.);
                line.append(&chord);
            }
            let row = gtk::ListBoxRow::builder()
                .activatable(!keys)
                .child(&line)
                .build();
            self.list.append(&row);
        }
        self.rows.replace(hits);
        self.list.select_row(self.list.row_at_index(0).as_ref());
        self.scroll.vadjustment().set_value(0.);
    }
    fn choose(&self, row: &gtk::ListBoxRow) {
        if self.keys.is_active() {
            return;
        }
        if let Some(window) = self.window.upgrade()
            && window.is_visible()
            && let Some(item) = self.rows.borrow().get(row.index() as usize)
        {
            window.close();
            (self.open)(&item.target);
        }
    }
    fn step(&self, delta: i32) {
        let n = self.rows.borrow().len() as i32;
        if n == 0 {
            return;
        }
        let current = self.list.selected_row().map_or(0, |r| r.index());
        let index = if delta.abs() == 1 {
            (current + delta).rem_euclid(n)
        } else {
            (current + delta).clamp(0, n - 1)
        };
        if let Some(row) = self.list.row_at_index(index) {
            self.list.select_row(Some(&row));
            if let Some(b) = row.compute_bounds(&self.list) {
                self.scroll
                    .vadjustment()
                    .clamp_page(b.y() as f64, (b.y() + b.height()) as f64);
            }
            self.entry.grab_focus_without_selecting();
        }
    }
    fn connect(self: &Rc<Self>, window: &gtk::Window) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.filter()
            }
        });
        let weak = Rc::downgrade(self);
        self.entry.connect_activate(move |_| {
            if let Some(p) = weak.upgrade()
                && let Some(row) = p.list.selected_row()
            {
                p.choose(&row);
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(p) = weak.upgrade() {
                p.choose(row)
            }
        });
        let weak = Rc::downgrade(self);
        self.keys.connect_toggled(move |_| {
            if let Some(p) = weak.upgrade() {
                p.filter();
                p.entry.grab_focus_without_selecting();
            }
        });
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let p = self.clone();
        controller.connect_key_pressed(move |_, key, _, mods| {
            match key {
                gdk::Key::Escape => {
                    if let Some(w) = p.window.upgrade() {
                        w.close()
                    }
                }
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab
                    if mods.contains(gdk::ModifierType::CONTROL_MASK) =>
                {
                    p.keys.set_active(!p.keys.is_active())
                }
                gdk::Key::Up => p.step(-1),
                gdk::Key::Down => p.step(1),
                gdk::Key::Page_Up => p.step(-7),
                gdk::Key::Page_Down => p.step(7),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(controller);
    }
}

impl Client {
    pub fn show_actions(&self) {
        if !self.foreground {
            return;
        }
        let window = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Actions and shortcuts")
            .default_width(620)
            .default_height(456)
            .build();
        window.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(29);
        let head = gtk::Box::new(H, 9);
        let count = ui::label("", "minor");
        head.append(&ui::label("ACTIONS  /", "section"));
        head.append(&count);
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("Search actions, /commands or keys")
            .max_length(160)
            .build();
        entry.add_css_class("task-search");
        entry.update_property(&[gtk::accessible::Property::Label(
            "Search actions and shortcuts",
        )]);
        head.append(&entry);
        let keys = gtk::ToggleButton::with_label("Shortcuts");
        keys.add_css_class("task-filter");
        keys.set_tooltip_text(Some("Show the keyboard reference  ·  Ctrl Tab"));
        head.append(&keys);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .min_content_height(110)
            .margin_start(8)
            .margin_end(18)
            .margin_top(9)
            .margin_bottom(11)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        scroll.add_css_class("sidebar");
        let panel = press::plate(&scroll, &list, Style::Panel);
        panel.set_vexpand(true);
        body.append(&panel);
        let note = ui::label("", "minor");
        note.add_css_class("task-footnote");
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let tx = self.active.tx.clone();
        let search = self.ui.history_search.button.downgrade();
        let settings = self.ui.workspaces.button.downgrade();
        let parent = self.ui.window.downgrade();
        let open = Box::new(move |target: &Target| match target {
            Target::Open(event) | Target::Codex(event) => emit(&tx, event()),
            Target::Search => {
                if let Some(b) = search.upgrade() {
                    b.emit_clicked()
                }
            }
            Target::Settings => {
                if let Some(b) = settings.upgrade() {
                    b.emit_clicked()
                }
            }
            Target::Help => {
                if let Some(w) = parent.upgrade() {
                    commands::help(&w)
                }
            }
            Target::Hint => {}
        });
        let picker = Rc::new(Picker {
            window: window.downgrade(),
            entry,
            keys,
            count,
            note,
            list,
            scroll,
            web: self.web.active,
            rows: RefCell::default(),
            open,
        });
        picker.filter();
        picker.connect(&window);
        window.present();
        picker.entry.grab_focus();
    }
}
