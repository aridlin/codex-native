//! File and Canvas search. Text tags never alter the selection, edit history
//! or file content. Only the current hit gets a tag, even for dense matches.
use super::{H, Pane, click, icon};
use crate::find::{Span, text_matches};
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const MAX_CHARS: i32 = 1_048_576;
const TARGET: &str = "searchable-preview";

// Transcript Find also runs in the window's capture phase. Defer those
// shortcuts while the preview owns focus, including the entry's inner text.
pub(crate) fn has_search_focus(win: &gtk::ApplicationWindow) -> bool {
    let focus = gtk::prelude::GtkWindowExt::focus(win);
    std::iter::successors(focus, |w| w.parent()).any(|w| w.has_css_class(TARGET))
}

#[derive(Default)]
struct Results {
    hits: Vec<Span>,
    index: usize,
}

impl Results {
    fn step(&mut self, backward: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.index = (self.index + if backward { n - 1 } else { 1 }) % n;
        }
    }
}

pub(super) struct Search {
    pub bar: gtk::Box,
    pub button: gtk::Button,
    field: gtk::Entry,
    count: gtk::Label,
    arrows: [gtk::Button; 2],
    dismiss: gtk::Button,
    editor: gtk::TextView,
    tag: gtk::TextTag,
    line: gtk::TextTag,
    mark: gtk::TextMark,
    results: RefCell<Results>,
    timer: RefCell<Option<glib::SourceId>>,
    generation: Cell<u64>,
}

impl Search {
    pub fn new(editor: &gtk::TextView) -> Self {
        let bar = gtk::Box::new(H, 3);
        bar.add_css_class("file-find");
        let field = gtk::Entry::new();
        field.set_placeholder_text(Some("Find text"));
        field.set_width_chars(4);
        field.set_max_length(512);
        field.set_hexpand(true);
        bar.append(&field);
        let count = gtk::Label::new(None);
        bar.append(&count);
        let arrows = [
            icon("go-up-symbolic", "Previous match · Shift Enter"),
            icon("go-down-symbolic", "Next match · Enter"),
        ];
        for b in &arrows {
            bar.append(b);
            b.set_sensitive(false);
        }
        let dismiss = icon("window-close-symbolic", "Close search · Esc");
        bar.append(&dismiss);
        bar.set_visible(false);
        let buffer = editor.buffer();
        let tag = gtk::TextTag::builder()
            .background("#86ee76")
            .foreground("#031c10")
            .build();
        buffer.tag_table().add(&tag);
        let line = gtk::TextTag::builder()
            .paragraph_background("#225238")
            .build();
        buffer.tag_table().add(&line);
        let mark = buffer.create_mark(None, &buffer.start_iter(), true);
        Self {
            bar,
            button: icon("edit-find-symbolic", "Find in text · Ctrl F"),
            field,
            count,
            arrows,
            dismiss,
            editor: editor.clone(),
            tag,
            line,
            mark,
            results: RefCell::default(),
            timer: RefCell::default(),
            generation: Cell::new(0),
        }
    }

    pub fn raise(&self) {
        let priority = self.editor.buffer().tag_table().size() - 1;
        if self.tag.priority() != priority {
            self.tag.set_priority(priority);
        }
    }

    pub fn jump(&self, line: usize) -> bool {
        let b = self.editor.buffer();
        let Some(start) = line
            .checked_sub(1)
            .and_then(|i| i.try_into().ok())
            .and_then(|i| b.iter_at_line(i))
        else {
            return false;
        };
        let mut end = start;
        end.forward_line();
        b.apply_tag(&self.line, &start, &end);
        b.move_mark(&self.mark, &start);
        self.editor.scroll_to_mark(&self.mark, 0.05, true, 0.0, 0.5);
        true
    }

    fn open(&self) {
        self.bar.set_visible(true);
        self.field.grab_focus();
        self.field.select_region(0, -1);
    }

    fn clear_tag(&self) {
        let b = self.editor.buffer();
        let (a, end) = b.bounds();
        b.remove_tag(&self.tag, &a, &end);
    }

    fn reset(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        self.clear_tag();
        self.results.take();
        self.count.set_text("");
        for b in &self.arrows {
            b.set_sensitive(false);
        }
    }

    pub fn close(&self) {
        self.bar.set_visible(false);
        self.reset();
        self.field.set_text("");
    }

    fn navigate(&self, backward: bool) {
        self.results.borrow_mut().step(backward);
        self.reveal(true);
    }

    fn reveal(&self, scroll: bool) {
        let r = self.results.borrow();
        let Some(hit) = r.hits.get(r.index) else {
            return;
        };
        self.clear_tag();
        self.raise();
        self.count
            .set_text(&format!("{}/{}", r.index + 1, r.hits.len()));
        let b = self.editor.buffer();
        let start = b.iter_at_offset(hit.start);
        b.apply_tag(&self.tag, &start, &b.iter_at_offset(hit.end));
        if scroll {
            b.move_mark(&self.mark, &start);
            self.editor.scroll_to_mark(&self.mark, 0.05, true, 0.0, 0.5);
        }
    }
}

fn schedule(s: &Pane, typed: bool) {
    let f = &s.search;
    if !f.bar.is_visible() {
        return;
    }
    let old = if typed { 0 } else { f.results.borrow().index };
    f.reset();
    if f.field.text().is_empty() {
        return;
    }
    if s.editor.buffer().char_count() > MAX_CHARS {
        f.count.set_text("Too large");
        f.count
            .set_tooltip_text(Some("Find supports up to 1,048,576 characters"));
        return;
    }
    f.count.set_tooltip_text(None);
    f.count.set_text("…");
    let ticket = f.generation.get();
    let weak = Rc::downgrade(s);
    let id = glib::timeout_add_local_once(Duration::from_millis(100), move || {
        let Some(s) = weak.upgrade() else { return };
        s.search.timer.take();
        let query = s.search.field.text();
        let b = s.editor.buffer();
        let (a, z) = b.bounds();
        let text = b.text(&a, &z, false);
        glib::MainContext::default().spawn_local(async move {
            let hits = gtk::gio::spawn_blocking(move || text_matches(text.as_gstr(), &query))
                .await
                .unwrap_or_default();
            let Some(s) = weak
                .upgrade()
                .filter(|s| s.search.generation.get() == ticket)
            else {
                return;
            };
            let f = &s.search;
            if hits.is_empty() {
                f.count.set_text("No match");
                return;
            }
            for b in &f.arrows {
                b.set_sensitive(true);
            }
            f.results.replace(Results {
                index: old.min(hits.len() - 1),
                hits,
            });
            f.reveal(typed && f.field.focus_child().is_some());
        });
    });
    f.timer.replace(Some(id));
}

pub(super) fn connect(s: &Pane, win: &gtk::ApplicationWindow) {
    let f = &s.search;
    // The copy button is available only for loaded text documents and Canvas.
    s.copy
        .bind_property("visible", &f.button, "visible")
        .sync_create()
        .build();
    let weak = Rc::downgrade(s);
    s.copy.connect_visible_notify(move |b| {
        if let Some(s) = weak.upgrade() {
            if b.property::<bool>("visible") {
                s.root.add_css_class(TARGET);
            } else {
                s.root.remove_css_class(TARGET);
            }
        }
    });
    click(s, &f.button, |s| s.search.open());
    click(s, &f.dismiss, |s| {
        s.search.close();
        s.editor.grab_focus();
    });
    for (i, b) in f.arrows.iter().enumerate() {
        click(s, b, move |s| {
            s.search.navigate(i == 0);
            s.search.field.grab_focus_without_selecting();
        });
    }
    let weak = Rc::downgrade(s);
    f.field.connect_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            schedule(&s, true);
        }
    });
    let weak = Rc::downgrade(s);
    s.editor.buffer().connect_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            schedule(&s, false);
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let pass = glib::Propagation::Proceed;
        let Some(s) = weak.upgrade() else { return pass };
        let f = &s.search;
        if !crate::find::search_key(key, mods) || !f.button.is_mapped() {
            return pass;
        }
        let compact = s
            .root
            .parent()
            .and_downcast::<gtk::Paned>()
            .and_then(|p| p.start_child())
            .is_some_and(|c| !c.is_mapped());
        if !compact && s.root.focus_child().is_none() {
            return pass;
        }
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        if (ctrl && !shift && key == gdk::Key::f) || (key == gdk::Key::F3 && !f.bar.is_visible()) {
            f.open();
        } else if !f.bar.is_visible() {
            return pass;
        } else if key == gdk::Key::Escape {
            f.close();
            s.editor.grab_focus();
        } else if key == gdk::Key::F3
            || (matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                && (f.field.has_focus() || f.field.focus_child().is_some()))
        {
            f.navigate(shift);
        } else {
            return pass;
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_results_and_singleton_are_stable() {
        let text = glib::GString::from("red blue green");
        for query in ["", "RED", "missing"] {
            let mut r = Results {
                hits: text_matches(text.as_gstr(), query),
                index: 0,
            };
            assert_eq!(r.hits.len(), usize::from(query == "RED"));
            r.step(true);
            r.step(false);
            assert_eq!(r.index, 0);
        }
    }

    #[test]
    fn search_literal_unicode_and_wrap() {
        let text = glib::GString::from("👍 λ [łódź] + [ŁÓDŹ]");
        let hits = text_matches(text.as_gstr(), "[ŁÓDŹ]");
        assert_eq!(
            hits,
            [Span { start: 4, end: 10 }, Span { start: 13, end: 19 }]
        );
        let mut r = Results { hits, index: 0 };
        for (backward, expected) in [(true, 1), (false, 0), (false, 1), (true, 0)] {
            r.step(backward);
            assert_eq!(r.index, expected);
        }
    }
}
