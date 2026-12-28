//! Render a snapshot alongside the existing editor. The original buffer owns
//! the undo stack and all Copy and Save actions use its exact contents.
use super::{Pane, State, V, click, press, ui};
use gtk::{gdk, glib, prelude::*};
use std::{cell::Cell, path::Path, rc::Rc};

pub(super) fn filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["md", "mdown", "markdown", "mkd"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

fn check(text: &str) -> Result<(), &'static str> {
    if text.len() > 64 * 1024 {
        Err("Markdown preview supports up to 64 KiB.")
    } else if text.trim().is_empty() {
        Err("Add some text before previewing Markdown.")
    } else if text.matches('|').take(1025).count() > 1024 {
        // Each pipe can start a native table cell. Bound the total even
        // across independent tables separated by fenced code.
        Err("Too many table separators for Markdown preview.")
    } else {
        Ok(())
    }
}

pub(super) struct Markdown {
    pub view: gtk::ScrolledWindow,
    pub button: gtk::Button,
    label: gtk::Label,
    selection: Cell<Option<(i32, i32)>>,
}

impl Markdown {
    pub fn new(parent: &gtk::Box, line: &gtk::Box) -> Self {
        let view = gtk::ScrolledWindow::builder()
            .focusable(true)
            .visible(false)
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        parent.append(&view);
        let label = ui::label("PREVIEW MARKDOWN", "action");
        let button = gtk::Button::new();
        button.add_css_class("markdown-mode");
        button.set_visible(false);
        press::key(&button, &label, press::Style::Key);
        line.append(&button);
        let markdown = Self {
            view,
            button,
            label,
            selection: Cell::new(None),
        };
        markdown.describe(false);
        markdown
    }
    pub fn active(&self) -> bool {
        self.selection.get().is_some()
    }
    fn describe(&self, rendered: bool) {
        let (caption, hint) = if rendered {
            ("SOURCE", "Show Markdown source  ·  Ctrl M")
        } else {
            ("PREVIEW MARKDOWN", "Render as Markdown  ·  Ctrl M")
        };
        self.label.set_text(caption);
        self.button.set_tooltip_text(Some(hint));
        self.button
            .update_property(&[gtk::accessible::Property::Label(hint)]);
    }
}

impl State {
    fn switch_markdown(self: &Pane) {
        if self.prompting.get() || self.saving.get() || !self.markdown.button.is_mapped() {
            return;
        }
        if self.show_source().is_some() {
            self.editor.grab_focus();
        } else {
            self.show_markdown(0.);
        }
    }

    pub(super) fn show_markdown(self: &Pane, scroll: f64) {
        let buffer = self.editor.buffer();
        let body = gtk::Box::new(V, 6);
        body.add_css_class("transcript");
        body.add_css_class("markdown-page");
        let source = ui::content(&self.editor);
        if let Err(message) = check(&source) {
            self.status(message);
            self.editor.grab_focus();
            return;
        }
        if !crate::transcript::render_markdown(&body, &source) {
            self.status("Markdown preview supports up to 128 blocks.");
            self.editor.grab_focus();
            return;
        }
        let mode = &self.markdown;
        mode.selection.set(Some((
            buffer.cursor_position(),
            buffer.iter_at_mark(&buffer.selection_bound()).offset(),
        )));
        self.search.close();
        self.scroll.set_visible(false);
        self.undo.set_visible(false);
        self.redo.set_visible(false);
        self.copy.set_tooltip_text(Some("Copy Markdown source"));
        self.search
            .button
            .set_tooltip_text(Some("Find in source  ·  Ctrl F"));
        mode.describe(true);
        mode.view.set_child(Some(&body));
        mode.view.set_visible(true);
        mode.view.grab_focus();
        let adj = mode.view.vadjustment();
        adj.set_value(scroll);
        // Wait until GTK has measured the new document before restoring.
        // Tying this to the body also retires a pending scroll on close.
        let first = Cell::new(true);
        body.add_tick_callback(move |_, _| {
            if first.replace(false) {
                return glib::ControlFlow::Continue;
            }
            adj.set_value(scroll);
            glib::ControlFlow::Break
        });
    }

    pub(super) fn show_source(&self) -> Option<f64> {
        let mode = &self.markdown;
        let (cursor, anchor) = mode.selection.take()?;
        let offset = mode.view.vadjustment().value();
        mode.view.set_visible(false);
        mode.view.set_child(gtk::Widget::NONE);
        mode.describe(false);
        self.copy.set_tooltip_text(Some("Copy text"));
        self.search.button.set_tooltip_text(Some("Find  ·  Ctrl F"));
        self.undo.set_visible(self.editor.is_editable());
        self.redo.set_visible(self.editor.is_editable());
        self.scroll.set_visible(true);
        let buffer = self.editor.buffer();
        buffer.select_range(
            &buffer.iter_at_offset(cursor),
            &buffer.iter_at_offset(anchor),
        );
        Some(offset)
    }
}

pub(super) fn connect(s: &Pane) {
    click(s, &s.markdown.button, State::switch_markdown);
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
        let Some(s) = weak.upgrade() else { return pass };
        match key {
            gdk::Key::m if s.office.button.is_mapped() => s.switch_document(),
            gdk::Key::m if s.sheet.button.is_mapped() => s.toggle_sheet(),
            gdk::Key::m if s.markdown.button.is_mapped() => s.switch_markdown(),
            gdk::Key::s if s.markdown.active() && s.editor.is_editable() => s.save_as(),
            _ => return pass,
        }
        glib::Propagation::Stop
    });
    s.root.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_preview_recognizes_only_markdown_names() {
        for name in ["notes.md", "Project.MD", "Week 1.Markdown", "notes.mdown"] {
            assert!(filename(name));
        }
        for name in ["notes.md.txt", "markdown", "md.rs", "notes.pdf"] {
            assert!(!filename(name));
        }
    }
    #[test]
    fn markdown_limits_apply_to_bytes_and_the_entire_document() {
        assert!(check("  \n\t").is_err());
        assert!(check(&"ą".repeat(32768)).is_ok());
        assert!(check(&"ą".repeat(32769)).is_err());
        assert!(check(&"A | B\n--|--\n".repeat(512)).is_ok());
        assert!(check(&"A | B\n--|--\n".repeat(513)).is_err());
    }
}
