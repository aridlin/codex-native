use super::{Index, Key, Mark, store};
use crate::{
    icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::rc::Rc;

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    index: Index,
    titles: std::collections::HashMap<String, String>,
    go: Box<dyn Fn(Key)>,
}
fn button(text: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}

pub(super) fn open(
    parent: &gtk::ApplicationWindow,
    index: Index,
    edit: Option<Mark>,
    titles: std::collections::HashMap<String, String>,
    go: impl Fn(Key) + 'static,
) -> gtk::Window {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title("Bookmarks")
        .default_width(588)
        .build();
    let panel = Rc::new(Panel {
        window: w.downgrade(),
        index,
        titles,
        go: Box::new(go),
    });
    if let Some(mark) = edit {
        panel.edit(mark, false)
    } else {
        panel.list()
    }
    w.present();
    w
}
impl Panel {
    fn close(&self) {
        if let Some(w) = self.window.upgrade() {
            w.close()
        }
    }
    fn frame(self: &Rc<Self>, title: &str) -> gtk::Box {
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(14);
        body.set_margin_bottom(28);
        let head = gtk::Box::new(H, 10);
        head.append(&icons::icon("bookmark-filled"));
        head.append(&ui::label("BOOKMARKS   /", "section"));
        let caption = ui::short(title);
        caption.add_css_class("title");
        head.append(&caption);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close bookmarks"));
        let p = self.clone();
        close.connect_clicked(move |_| p.close());
        head.append(&close);
        body.append(&head);
        body
    }
    fn show(self: &Rc<Self>, body: &gtk::Box, on_escape: impl Fn() + 'static) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                on_escape();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        body.add_controller(keys);
        w.set_child(Some(&press::plate(body, body, Style::Paper)));
    }
    fn list(self: &Rc<Self>) {
        let body = self.frame("Saved replies");
        let search = gtk::Entry::builder()
            .placeholder_text("Find a label or loaded chat")
            .max_length(160)
            .build();
        search.add_css_class("jump-search");
        body.append(&press::plate(&search, &search, Style::Field));
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(246)
            .child(&list)
            .vexpand(true)
            .build();
        scroll.add_css_class("sidebar");
        scroll.add_css_class("bookmark-list");
        let empty = ui::label("No matching bookmarks", "minor");
        empty.set_halign(gtk::Align::Center);
        list.set_placeholder(Some(&empty));
        body.append(&scroll);
        let foot = gtk::Box::new(H, 8);
        let note = ui::short("");
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        let edit = button("Edit", Style::Key);
        let open = button("Open  ↵", Style::Primary);
        foot.append(&note);
        foot.append(&edit);
        foot.append(&open);
        body.append(&foot);
        let state = self.index.0.borrow();
        let mut words = vec![];
        if state.rows.is_empty() {
            empty.set_label("Use the bookmark icon below a Codex reply.");
        }
        for mark in &state.rows {
            let row = gtk::Box::new(H, 9);
            row.set_margin_top(5);
            row.set_margin_bottom(5);
            row.set_margin_start(9);
            row.set_margin_end(9);
            row.append(&icons::icon("bookmark"));
            let label = ui::short(&mark.name);
            label.set_tooltip_text(Some(&mark.name));
            row.append(&label);
            let name = self
                .titles
                .get(&mark.key.thread)
                .map(String::as_str)
                .unwrap_or("Codex");
            let tag = ui::short(name);
            tag.set_max_width_chars(17);
            tag.set_hexpand(false);
            tag.add_css_class("minor");
            tag.set_tooltip_text(Some(name));
            row.append(&tag);
            words.push(format!("{} {}", mark.name, name).to_lowercase());
            list.append(&row);
        }
        let session = state.path.is_none();
        drop(state);
        let p = self.clone();
        let chosen = Rc::new(move |row: &gtk::ListBoxRow, editing: bool| {
            let mark = p.index.0.borrow().rows.get(row.index() as usize).cloned();
            if let Some(m) = mark {
                if editing {
                    p.edit(m, true)
                } else {
                    p.close();
                    (p.go)(m.key);
                }
            }
        });
        let select = chosen.clone();
        list.connect_row_activated(move |_, row| select(row, false));
        for (b, editing) in [(&edit, true), (&open, false)] {
            let list = list.downgrade();
            let select = chosen.clone();
            b.connect_clicked(move |_| {
                if let Some(row) = list.upgrade().and_then(|l| l.selected_row()) {
                    select(&row, editing)
                }
            });
        }
        let next = open.clone();
        search.connect_activate(move |_| {
            if next.is_sensitive() {
                next.emit_clicked()
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let rows = list.clone();
        let sc = scroll.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            let delta = match k {
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            let mut i = rows.selected_row().map_or(-1, |r| r.index()) + delta;
            while i >= 0 {
                let Some(row) = rows.row_at_index(i) else {
                    break;
                };
                if row.is_visible() {
                    rows.select_row(Some(&row));
                    if let Some(bounds) = row.compute_bounds(&rows) {
                        let y = f64::from(bounds.y());
                        sc.vadjustment()
                            .clamp_page(y, y + f64::from(bounds.height()));
                    }
                    break;
                }
                i += delta;
            }
            glib::Propagation::Stop
        });
        search.add_controller(keys);
        let filter = move |e: &gtk::Entry| {
            let q = e.text().to_lowercase();
            let mut first = None;
            let mut count = 0;
            for (i, w) in words.iter().enumerate() {
                let Some(row) = list.row_at_index(i as i32) else {
                    continue;
                };
                let visible = q.split_whitespace().all(|word| w.contains(word));
                row.set_visible(visible);
                if visible {
                    count += 1;
                    if first.is_none() {
                        first = Some(row)
                    }
                }
            }
            list.select_row(first.as_ref());
            empty.set_visible(first.is_none());
            edit.set_sensitive(first.is_some());
            open.set_sensitive(first.is_some());
            scroll.vadjustment().set_value(0.);
            let scope = if session {
                "This window"
            } else {
                "Saved locally"
            };
            note.set_label(&format!(
                "{count} / {}   ·   {scope}    ↑ ↓  Select",
                words.len()
            ));
        };
        filter(&search);
        search.connect_changed(filter);
        let p = self.clone();
        self.show(&body, move || p.close());
        search.grab_focus();
    }
    fn edit(self: &Rc<Self>, mark: Mark, in_list: bool) {
        let s = self.index.0.borrow();
        let old = s.rows.iter().find(|r| r.key == mark.key);
        let body = self.frame(if old.is_some() {
            "Edit label"
        } else {
            "Save reply"
        });
        let name = gtk::Entry::builder()
            .max_length(96)
            .text(old.unwrap_or(&mark).name.as_str())
            .build();
        name.add_css_class("jump-search");
        body.append(&press::plate(&name, &name, Style::Field));
        let note = ui::label(
            if s.path.is_some() {
                "Saves this label and a link locally. Press F9 to return."
            } else {
                "Kept in this window. Press F9 to return."
            },
            "minor",
        );
        note.set_wrap(true);
        note.add_css_class("task-footnote");
        body.append(&note);
        let foot = gtk::Box::new(H, 8);
        let remove = gtk::Button::with_label("Remove");
        remove.set_visible(old.is_some());
        drop(s);
        let spacer = gtk::Box::new(H, 0);
        spacer.set_hexpand(true);
        let cancel = gtk::Button::with_label("Cancel");
        let save = button("Save  ↵", Style::Primary);
        foot.append(&remove);
        foot.append(&spacer);
        foot.append(&cancel);
        foot.append(&save);
        body.append(&foot);
        let p = self.clone();
        let done = move || if in_list { p.list() } else { p.close() };
        let change = Rc::new({
            let done = done.clone();
            let index = self.index.clone();
            let key = mark.key;
            let note = note.clone();
            move |name: Option<&str>| {
                let mut state = index.0.borrow_mut();
                match store::change(state.path.as_deref(), &state.rows, &key, name) {
                    Ok(rows) => {
                        state.replace(rows);
                        drop(state);
                        done()
                    }
                    Err(e) => {
                        note.add_css_class("error");
                        note.set_label(e)
                    }
                }
            }
        });
        let accept = change.clone();
        name.connect_activate(move |entry| {
            if entry.is_editable() {
                accept(Some(&entry.text()))
            }
        });
        let field = name.downgrade();
        let submit = change.clone();
        save.connect_clicked(move |_| {
            if let Some(e) = field.upgrade() {
                submit(Some(&e.text()))
            }
        });
        let field = name.clone();
        remove.connect_clicked(move |b| {
            if field.is_editable() {
                field.set_editable(false);
                save.set_sensitive(false);
                note.set_label("Remove this bookmark? The reply stays in the conversation.");
                b.set_label("Confirm removal");
            } else {
                change(None)
            }
        });
        let abort = done.clone();
        cancel.connect_clicked(move |_| abort());
        self.show(&body, done);
        name.grab_focus();
        name.select_region(0, -1);
    }
}
