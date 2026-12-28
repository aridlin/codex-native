//! Separate GTK buffers keep edits, selections and undo histories local. Only
//! the active document needs the editor, search bar and syntax timer.
mod changes;
mod lines;

use super::{H, Pane, State, V, click, file_name, icon, ui};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const MAX_DOCS: usize = 8;
const OPEN_LIMIT: usize = 1_048_576;
const TOTAL_LIMIT: usize = 4 * OPEN_LIMIT;
fn room(count: usize, used: usize, new: usize) -> Result<(), &'static str> {
    if count >= MAX_DOCS {
        Err("Eight canvases open. Close one before opening another.")
    } else if new > OPEN_LIMIT {
        Err("Open a selection of up to 1,048,576 characters.")
    } else if used.saturating_add(new) > TOTAL_LIMIT {
        Err("Close a large canvas before opening another.")
    } else {
        Ok(())
    }
}

fn unique(base: &str, names: &[String]) -> String {
    if !names.iter().any(|name| name == base) {
        return base.into();
    }
    let (stem, ext) = base.rsplit_once('.').unwrap_or((base, "txt"));
    for n in 2.. {
        let candidate = format!("{stem}-{n}.{ext}");
        if !names.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn step(current: usize, count: usize, previous: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (current + if previous { count - 1 } else { 1 }) % count
}

struct Document {
    buffer: gtk::TextBuffer,
    baseline: RefCell<String>,
    saved: Cell<bool>,
    name: RefCell<String>,
    cursor: Cell<(i32, i32)>,
    scroll: Cell<f64>,
    rendered: Cell<Option<f64>>,
}

pub(super) struct Documents {
    preview: gtk::TextBuffer,
    docs: RefCell<Vec<Rc<Document>>>,
    latest: Cell<usize>,
    button: gtk::MenuButton,
    popup: gtk::Popover,
    rows: gtk::Box,
    badge: gtk::Label,
    add: gtk::Button,
    lines: gtk::MenuButton,
    changes: gtk::Button,
    changes_window: glib::WeakRef<gtk::Window>,
    quitting: Cell<bool>,
}

impl Documents {
    pub fn new(top: &gtk::Box, preview: gtk::TextBuffer) -> Self {
        let button = gtk::MenuButton::new();
        button.add_css_class("canvas-switcher");
        button.set_tooltip_text(Some("Open canvases  ·  Ctrl Page Up / Down"));
        button.set_visible(false);
        top.append(&button);
        let popup = gtk::Popover::new();
        popup.set_halign(gtk::Align::End);
        popup.set_position(gtk::PositionType::Bottom);
        let body = gtk::Box::new(V, 6);
        body.add_css_class("canvas-list");
        let head = gtk::Box::new(H, 8);
        let title = ui::label("OPEN CANVASES", "section");
        title.set_hexpand(true);
        head.append(&title);
        let badge = ui::label("", "minor");
        head.append(&badge);
        body.append(&head);
        let rows = gtk::Box::new(V, 4);
        body.append(
            &gtk::ScrolledWindow::builder()
                .child(&rows)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .min_content_width(286)
                .propagate_natural_height(true)
                .max_content_height(292)
                .build(),
        );
        let add = gtk::Button::with_label("+  New canvas");
        add.add_css_class("canvas-add");
        body.append(&add);
        popup.set_child(Some(&body));
        button.set_popover(Some(&popup));
        Self {
            preview,
            docs: RefCell::default(),
            latest: Cell::new(0),
            button,
            popup,
            rows,
            badge,
            add,
            lines: gtk::MenuButton::new(),
            changes: gtk::Button::with_label("Changes"),
            changes_window: glib::WeakRef::new(),
            quitting: Cell::new(false),
        }
    }
    fn active(&self, buffer: &gtk::TextBuffer) -> Option<Rc<Document>> {
        self.docs
            .borrow()
            .iter()
            .find(|doc| doc.buffer == *buffer)
            .cloned()
    }
    fn index(&self, doc: &Document) -> Option<usize> {
        self.docs
            .borrow()
            .iter()
            .position(|d| d.buffer == doc.buffer)
    }
    fn at(&self, index: usize) -> Option<Rc<Document>> {
        self.docs.borrow().get(index).cloned()
    }
    fn edited(&self) -> Vec<Rc<Document>> {
        self.docs
            .borrow()
            .iter()
            .filter(|d| d.buffer.is_modified())
            .cloned()
            .collect()
    }
    pub fn sync(&self, buffer: &gtk::TextBuffer) {
        self.changes.set_sensitive(buffer.is_modified());
        let docs = self.docs.borrow();
        self.button.set_visible(!docs.is_empty());
        if docs.is_empty() {
            return;
        }
        let dirty = docs.iter().any(|doc| doc.buffer.is_modified());
        let prefix = if dirty { "• " } else { "" };
        let count = docs.len();
        let text = match docs.iter().position(|d| d.buffer == *buffer) {
            Some(i) => format!("{prefix}{} / {count}", i + 1),
            None => format!("{prefix}Canvas {count}"),
        };
        self.button.set_label(&text);
        if dirty {
            self.button.add_css_class("changed");
        } else {
            self.button.remove_css_class("changed");
        }
    }
}

pub(super) fn connect(s: &Pane) {
    let list = &s.canvases;
    lines::connect(s);
    changes::connect(s);
    click(s, &list.add, |s| {
        s.canvases.button.popdown();
        s.write_canvas("", "");
    });
    let weak = Rc::downgrade(s);
    list.popup.connect_show(move |_| {
        if let Some(s) = weak.upgrade() {
            s.list_canvases();
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let pass = glib::Propagation::Proceed;
        if !mods.contains(gdk::ModifierType::CONTROL_MASK)
            || mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK)
        {
            return pass;
        }
        let Some(s) = weak.upgrade() else {
            return pass;
        };
        let list = &s.canvases;
        if s.prompting.get() || s.saving.get() || list.popup.is_visible() {
            return pass;
        }
        match key {
            gdk::Key::d if s.editor.is_editable() => {
                changes::show(&s);
            }
            gdk::Key::Page_Up | gdk::Key::Page_Down => {
                let n = list.docs.borrow().len();
                if n == 0 {
                    return pass;
                }
                let i = if s.editor.is_editable() {
                    step(list.latest.get(), n, key == gdk::Key::Page_Up)
                } else {
                    list.latest.get()
                };
                if let Some(doc) = list.at(i) {
                    s.activate_canvas(&doc);
                }
            }
            gdk::Key::w if s.editor.is_editable() => {
                if let Some(doc) = list.active(&s.editor.buffer()) {
                    s.close_canvas(doc);
                }
            }
            _ => return pass,
        }
        glib::Propagation::Stop
    });
    s.root.add_controller(keys);
}

impl State {
    fn list_canvases(self: &Pane) {
        let list = &self.canvases;
        while let Some(row) = list.rows.first_child() {
            list.rows.remove(&row);
        }
        let docs = list.docs.borrow();
        list.badge.set_text(&format!("{} / {MAX_DOCS}", docs.len()));
        list.add.set_sensitive(docs.len() < MAX_DOCS);
        for (i, doc) in docs.iter().enumerate() {
            let row = gtk::Box::new(H, 4);
            let open = gtk::Button::new();
            open.add_css_class("canvas-row");
            if self.editor.buffer() == doc.buffer {
                open.add_css_class("current");
            }
            let inside = gtk::Box::new(H, 8);
            let number = ui::label(&format!("{:02}", i + 1), "section");
            inside.append(&number);
            let name = ui::short(&doc.name.borrow());
            name.add_css_class("title");
            inside.append(&name);
            if doc.buffer.is_modified() {
                inside.append(&ui::label("EDITED", "canvas-dirty"));
            }
            open.set_tooltip_text(Some(&doc.name.borrow()));
            open.set_child(Some(&inside));
            let handle = Rc::downgrade(doc);
            click(self, &open, move |s| {
                if let Some(doc) = handle.upgrade() {
                    s.canvases.button.popdown();
                    s.activate_canvas(&doc);
                }
            });
            row.append(&open);
            let close = icon(
                "window-close-symbolic",
                "Close canvas  ·  Ctrl W when editing",
            );
            let handle = Rc::downgrade(doc);
            click(self, &close, move |s| {
                if let Some(doc) = handle.upgrade() {
                    s.canvases.button.popdown();
                    s.close_canvas(doc);
                }
            });
            row.append(&close);
            list.rows.append(&row);
        }
    }

    pub(super) fn remember_canvas(&self, preview: bool) {
        let b = self.editor.buffer();
        let rendered = self.show_source();
        if let Some(doc) = self.canvases.active(&b) {
            doc.rendered.set(rendered);
            doc.cursor.set((
                b.cursor_position(),
                b.iter_at_mark(&b.selection_bound()).offset(),
            ));
            doc.scroll.set(self.scroll.vadjustment().value());
        }
        if preview && b != self.canvases.preview {
            self.editor.set_buffer(Some(&self.canvases.preview));
        }
    }

    pub(super) fn write_canvas(self: &Pane, lang: &str, text: &str) {
        self.open_canvas(lang, text, false);
    }
    pub(super) fn write_copy(self: &Pane, lang: &str, text: &str) {
        self.open_canvas(lang, text, true);
    }
    fn open_canvas(self: &Pane, lang: &str, text: &str, from_file: bool) {
        if self.saving.get() || self.prompting.get() {
            return;
        }
        let list = &self.canvases;
        let docs = list.docs.borrow();
        let total = docs.iter().map(|d| d.buffer.char_count() as usize).sum();
        if let Err(message) = room(docs.len(), total, text.chars().count()) {
            gtk::AlertDialog::builder()
                .message("Cannot open another canvas")
                .detail(message)
                .build()
                .show(self.window.upgrade().as_ref());
            return;
        }
        let source = if from_file {
            self.file.borrow().as_ref().and_then(|p| {
                p.file_stem()?
                    .to_str()
                    .filter(|s| !s.chars().any(char::is_control))
                    .map(|n| n.chars().take(64).collect::<String>())
            })
        } else {
            None
        };
        let base = if let Some(stem) = source {
            file_name(lang).replacen("canvas", &format!("{stem}-copy"), 1)
        } else {
            file_name(lang)
        };
        let name = unique(
            &base,
            &docs
                .iter()
                .map(|d| d.name.borrow().clone())
                .collect::<Vec<_>>(),
        );
        drop(docs);
        let buffer = gtk::TextBuffer::new(Some(&list.preview.tag_table()));
        buffer.set_enable_undo(true);
        buffer.set_max_undo_levels(if text.len() > 128 * 1024 { 12 } else { 120 });
        buffer.begin_irreversible_action();
        let initial = text.replace('\0', "�");
        buffer.set_text(&initial);
        buffer.end_irreversible_action();
        buffer.set_modified(false);
        super::watch_buffer(self, &buffer);
        let weak = Rc::downgrade(self);
        buffer.connect_cursor_position_notify(move |b| {
            if let Some(s) = weak.upgrade()
                && s.editor.buffer() == *b
            {
                lines::position(&s);
            }
        });
        let doc = Rc::new(Document {
            buffer,
            baseline: RefCell::new(initial),
            saved: Cell::new(false),
            name: RefCell::new(name),
            cursor: Cell::new((0, 0)),
            scroll: Cell::new(0.0),
            rendered: Cell::new(None),
        });
        list.docs.borrow_mut().push(doc.clone());
        self.activate_canvas(&doc);
    }

    fn activate_canvas(self: &Pane, doc: &Document) {
        if self.prompting.get() || self.saving.get() {
            return;
        }
        let Some(index) = self.canvases.index(doc) else {
            return;
        };
        if self.editor.buffer() == doc.buffer {
            self.root.set_visible(true);
            if self.markdown.active() {
                self.markdown.view.grab_focus();
            } else {
                self.editor.grab_focus();
            }
            return;
        }
        self.clear_browser();
        self.file.take();
        self.canvases.latest.set(index);
        let generation = self.prepare(&doc.name.borrow(), true);
        self.editor.set_buffer(Some(&doc.buffer));
        lines::position(self);
        let (cursor, anchor) = doc.cursor.get();
        doc.buffer.select_range(
            &doc.buffer.iter_at_offset(cursor),
            &doc.buffer.iter_at_offset(anchor),
        );
        self.copy.set_visible(true);
        self.update_actions();
        self.editor.grab_focus();
        crate::syntax::apply(&doc.buffer, &doc.name.borrow());
        self.search.raise();
        let scroll = doc.scroll.get();
        self.scroll.vadjustment().set_value(scroll);
        if let Some(offset) = doc.rendered.get() {
            self.show_markdown(offset);
        }
        let weak = Rc::downgrade(self);
        self.editor.add_tick_callback(move |_, _| {
            if let Some(s) = weak.upgrade().filter(|s| s.epoch.get() == generation) {
                s.scroll.vadjustment().set_value(scroll);
            }
            glib::ControlFlow::Break
        });
    }

    pub(super) fn reopen(self: &Pane) {
        if let Some(doc) = self.canvases.at(self.canvases.latest.get()) {
            self.activate_canvas(&doc);
        } else {
            self.write_canvas("", "");
        }
    }

    pub(super) fn saved_canvas(&self, name: Option<&std::path::Path>, text: String) {
        if let Some(doc) = self.canvases.active(&self.editor.buffer()) {
            doc.baseline.replace(text);
            doc.saved.set(true);
            if let Some(name) = name {
                let name = name.to_string_lossy();
                doc.name.replace(name.to_string());
                self.name.set_text(&name);
                self.name.set_tooltip_text(Some(&name));
            }
        }
    }

    fn remove_canvas(self: &Pane, doc: &Document) {
        let list = &self.canvases;
        let Some(index) = list.index(doc) else { return };
        let active = self.editor.buffer() == doc.buffer;
        list.docs.borrow_mut().remove(index);
        let n = list.docs.borrow().len();
        let last = list.latest.get();
        let next = if index < last {
            last - 1
        } else {
            last.min(n.saturating_sub(1))
        };
        list.latest.set(next);
        if active {
            if let Some(d) = list.at(next) {
                self.activate_canvas(&d);
            } else {
                self.prepare("", false);
                self.root.set_visible(false);
            }
        }
        list.sync(&self.editor.buffer());
    }

    fn close_canvas(self: &Pane, doc: Rc<Document>) {
        if self.saving.get() || self.prompting.get() {
            return;
        }
        if !doc.buffer.is_modified() {
            self.remove_canvas(&doc);
            return;
        }
        let message = format!("Discard edits to {}?", doc.name.borrow());
        self.confirm_discard(&message, doc.clone(), move |s| s.remove_canvas(&doc));
    }

    fn confirm_discard(
        self: &Pane,
        message: &str,
        doc: Rc<Document>,
        op: impl FnOnce(&Pane) + 'static,
    ) {
        self.prompting.set(true);
        let s = self.clone();
        gtk::AlertDialog::builder()
            .message(message)
            .detail("Keep editing to save your changes with Save As.")
            .buttons(["Keep editing", "Discard"])
            .cancel_button(0)
            .default_button(0)
            .build()
            .choose(
                self.window.upgrade().as_ref(),
                None::<&gio::Cancellable>,
                move |result| {
                    s.prompting.set(false);
                    if matches!(result, Ok(1)) {
                        op(&s);
                    } else {
                        s.activate_canvas(&doc);
                    }
                },
            );
    }
    pub(super) fn quit_canvases(self: &Pane, win: &gtk::ApplicationWindow) -> glib::Propagation {
        if self.canvases.quitting.get() {
            return glib::Propagation::Proceed;
        }
        if self.saving.get() || self.prompting.get() {
            return glib::Propagation::Stop;
        }
        let dirty = self.canvases.edited();
        let Some(first) = dirty.first() else {
            return glib::Propagation::Proceed;
        };
        let doc = dirty
            .iter()
            .find(|d| d.buffer == self.editor.buffer())
            .unwrap_or(first);
        let message = if dirty.len() == 1 {
            format!("Discard edits to {}?", doc.name.borrow())
        } else {
            format!("Discard edits to {} canvases?", dirty.len())
        };
        let w = win.downgrade();
        self.confirm_discard(&message, doc.clone(), move |s| {
            if let Some(win) = w.upgrade() {
                s.canvases.quitting.set(true);
                win.close();
                s.canvases.quitting.set(false);
            }
        });
        glib::Propagation::Stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documents_have_distinct_names_without_changing_the_extension() {
        let names = ["canvas.rs", "canvas-2.rs", "canvas-4.rs"].map(String::from);
        assert_eq!(unique("canvas.rs", &names), "canvas-3.rs");
        assert_eq!(unique("canvas.md", &names), "canvas.md");
    }
    #[test]
    fn limits_are_checked_before_opening_a_new_buffer() {
        assert!(room(MAX_DOCS - 1, TOTAL_LIMIT - 1, 1).is_ok());
        assert!(room(MAX_DOCS, 0, 0).is_err());
        assert!(room(1, TOTAL_LIMIT, 1).is_err());
        assert!(room(0, 0, OPEN_LIMIT + 1).is_err());
    }
    #[test]
    fn tab_order_wraps_both_directions() {
        assert_eq!(step(0, 3, true), 2);
        assert_eq!(step(2, 3, false), 0);
        assert_eq!(step(0, 1, true), 0);
    }
}
