use super::{Action, Chat, Filter, Section};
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
use std::{cell::RefCell, rc::Rc};

pub(super) struct Dialog {
    pub window: gtk::Window,
    panel: gtk::Box,
    list: gtk::Box,
    note: gtk::Label,
    editor: Rc<Editor>,
    token: u64,
    tx: Sender,
    scroll: gtk::ScrolledWindow,
}
#[derive(Clone, Default)]
enum Mode {
    #[default]
    Create,
    Rename(String),
    Delete(String),
}
struct Editor {
    mode: Rc<RefCell<Mode>>,
    input: gtk::Entry,
    field: gtk::Overlay,
    warning: gtk::Label,
    save: gtk::Button,
    cancel: gtk::Button,
    note: gtk::Label,
}
impl Editor {
    fn show(&self, mode: Mode, name: &str) {
        self.note.set_text("");
        self.note.set_tooltip_text(None);
        let remove = matches!(mode, Mode::Delete(_));
        self.field.set_visible(!remove);
        self.warning.set_visible(remove);
        self.cancel.set_visible(!matches!(mode, Mode::Create));
        let (label, style) = match &mode {
            Mode::Create => ("CREATE", Style::Primary),
            Mode::Rename(_) => ("RENAME", Style::Primary),
            Mode::Delete(_) => ("DELETE", Style::Danger),
        };
        self.save.remove_css_class("primary");
        self.save.remove_css_class("danger");
        press::key(&self.save, &ui::label(label, "action"), style);
        if remove {
            self.warning
                .set_text(&format!("Delete “{name}”? Its chats become unfiled."));
            self.warning.set_tooltip_text(Some(&self.warning.text()));
            self.cancel.grab_focus();
        } else {
            self.input.set_text(name);
            if !matches!(mode, Mode::Create) {
                self.input.grab_focus();
                self.input.select_region(0, -1);
            }
        }
        self.mode.replace(mode);
    }
}
fn icon(name: &str, tip: &str) -> gtk::Button {
    let b = icons::button(name);
    b.set_tooltip_text(Some(tip));
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}
impl Dialog {
    pub(super) fn new(client: &Client, token: u64, chat: Option<&Chat>) -> Self {
        let tx = client.active.tx.clone();
        let window = gtk::Window::builder()
            .title("Codex sections")
            .transient_for(&client.ui.window)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(550)
            .default_height(440)
            .build();
        window.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(32);
        let head = gtk::Box::new(H, 8);
        let title = ui::label(
            if chat.is_some() {
                "MOVE CHAT    /    CODEX"
            } else {
                "SECTIONS    /    CODEX"
            },
            "section",
        );
        title.set_hexpand(true);
        head.append(&title);
        let close = icon("window-close-symbolic", "Close  ·  Esc");
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);
        let subtitle = ui::short(
            chat.map(|c| c.name.as_str())
                .unwrap_or("Choose a section to filter Recent."),
        );
        subtitle.add_css_class("title");
        subtitle.set_tooltip_text(Some(&subtitle.text()));
        body.append(&subtitle);
        let panel = gtk::Box::new(V, 10);
        let list = gtk::Box::new(V, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .margin_top(11)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(20)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let plate = press::plate(&scroll, &list, Style::Panel);
        plate.set_vexpand(true);
        panel.append(&plate);
        let bottom = gtk::Box::new(H, 6);
        let input = gtk::Entry::builder()
            .placeholder_text("New section name")
            .max_length(96)
            .margin_start(9)
            .margin_end(12)
            .build();
        let field = press::plate(&input, &input, Style::Field);
        field.set_hexpand(true);
        let warning = ui::label("", "minor");
        warning.set_wrap(true);
        warning.set_max_width_chars(32);
        warning.set_lines(3);
        warning.set_ellipsize(gtk::pango::EllipsizeMode::End);
        warning.set_hexpand(true);
        let cancel = gtk::Button::with_label("Cancel");
        let save = gtk::Button::new();
        bottom.append(&field);
        bottom.append(&warning);
        bottom.append(&cancel);
        bottom.append(&save);
        let mode = Rc::new(RefCell::new(Mode::Create));
        let note = ui::short("");
        note.add_css_class("minor");
        note.add_css_class("section-notice");
        warning.add_css_class("section-notice");
        let editor = Rc::new(Editor {
            mode: mode.clone(),
            input: input.clone(),
            save: save.clone(),
            cancel: cancel.clone(),
            warning,
            field,
            note: note.clone(),
        });
        let edit = Rc::downgrade(&editor);
        let weak = save.downgrade();
        input.connect_activate(move |_| {
            if let Some(b) = weak.upgrade()
                && b.is_sensitive()
            {
                b.emit_clicked()
            }
        });
        let t = tx.clone();
        let entry = input.downgrade();
        save.connect_clicked(move |_| {
            let Some(entry) = entry.upgrade() else { return };
            let text = entry.text().to_string();
            let action = match &*mode.borrow() {
                Mode::Delete(id) => Action::Delete(token, id.clone()),
                Mode::Rename(id) => Action::Save(token, Some(id.clone()), text),
                Mode::Create => Action::Save(token, None, text),
            };
            emit(&t, Event::Sections(action));
        });
        // The cancel callback only holds the editor through weak widget refs.
        let weak_cancel = cancel.downgrade();
        let weak_window = window.downgrade();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(b) = weak_cancel
                .upgrade()
                .filter(|b| b.is_visible() && b.is_sensitive())
            {
                b.emit_clicked()
            } else if let Some(w) = weak_window.upgrade() {
                w.close()
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        cancel.connect_clicked(move |_| {
            if let Some(edit) = edit.upgrade() {
                edit.show(Mode::Create, "")
            }
        });
        let t = tx.clone();
        window.connect_close_request(move |_| {
            emit(&t, Event::Sections(Action::Close(token)));
            glib::Propagation::Proceed
        });
        editor.show(Mode::Create, "");
        panel.append(&bottom);
        body.append(&panel);
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        window.present();
        Self {
            window,
            panel,
            list,
            note,
            editor,
            token,
            tx,
            scroll,
        }
    }
    pub(super) fn wait(&self, loading: bool) {
        self.panel.set_sensitive(false);
        self.message(if loading {
            "Reading sections…"
        } else {
            "Saving…"
        });
    }
    pub(super) fn ready(&self, text: &str) {
        self.panel.set_sensitive(self.list.first_child().is_some());
        self.message(text);
    }
    pub(super) fn message(&self, text: &str) {
        self.note.set_text(text);
        self.note.set_tooltip_text(Some(text));
    }
    fn row(&self, filter: Option<Filter>, current: bool, section: Option<&Section>) {
        let row = gtk::Box::new(H, 5);
        let b = gtk::Button::new();
        b.add_css_class("catalog-tool");
        let line = gtk::Box::new(H, 8);
        line.append(&icons::icon("folder-symbolic"));
        let name = filter
            .as_ref()
            .map(|f| f.name.as_str())
            .unwrap_or("All chats");
        let label = ui::short(name);
        label.add_css_class("title");
        b.set_tooltip_text(Some(name));
        line.append(&label);
        if current {
            line.append(&ui::label("CURRENT", "section"))
        }
        b.set_child(Some(&line));
        if current {
            b.add_css_class("section-current");
        }
        let tx = self.tx.clone();
        let token = self.token;
        b.connect_clicked(move |_| {
            emit(&tx, Event::Sections(Action::Choose(token, filter.clone())))
        });
        row.append(&b);
        if let Some(s) = section.filter(|s| !s.builtin()) {
            for (glyph, tip, mode) in [
                (
                    "document-edit-symbolic",
                    "Rename section",
                    Mode::Rename(s.id.clone()),
                ),
                (
                    "user-trash-symbolic",
                    "Delete section",
                    Mode::Delete(s.id.clone()),
                ),
            ] {
                let b = icon(glyph, tip);
                let name = s.name.clone();
                let editor = self.editor.clone();
                b.connect_clicked(move |_| editor.show(mode.clone(), &name));
                row.append(&b);
            }
        }
        self.list.append(&row)
    }
    pub(super) fn render(&self, sections: &[Section], chat: Option<&Chat>, scope: Option<&Filter>) {
        while let Some(w) = self.list.first_child() {
            self.list.remove(&w)
        }
        if chat.is_none() {
            self.row(None, scope.is_none(), None);
        }
        self.row(
            Some(Filter::unfiled()),
            chat.map(|c| c.current.is_none())
                .unwrap_or_else(|| scope.is_some_and(|s| s.id.is_none())),
            None,
        );
        for s in sections {
            let current = chat
                .map(|c| c.current.as_ref() == Some(&s.id))
                .unwrap_or_else(|| scope.and_then(|f| f.id.as_ref()) == Some(&s.id));
            self.row(Some(s.filter()), current, chat.is_none().then_some(s));
        }
        self.scroll.vadjustment().set_value(0.);
        self.editor.show(Mode::Create, "");
    }
}
