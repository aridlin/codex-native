//! File search and Canvas replacement. Only the current hit gets a tag,
//! even for dense matches. Searching never modifies the document.
use super::{H, Pane, V, click, icon, pdf};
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

// GTK addresses characters, not UTF-8 bytes. Walk gaps only once to keep
// case-sensitive literal searches linear for heavily repeated text.
fn locate(text: &glib::GStr, query: &str, exact: bool) -> Vec<Span> {
    if !exact {
        return text_matches(text, query);
    }
    if query.is_empty() {
        return Vec::new();
    }
    let length = query.chars().count() as i32;
    let text = text.as_str();
    let (mut byte, mut offset) = (0, 0);
    text.match_indices(query)
        .map(|(at, _)| {
            let start = offset + text[byte..at].chars().count() as i32;
            offset = start + length;
            byte = at + query.len();
            Span { start, end: offset }
        })
        .collect()
}

// Build one splice between the outermost matches. Never re-search inserted
// text in the same operation. Check expansion before allocating the result.
fn substitute(source: &str, hits: &[Span], replacement: &str, total: i32) -> Option<String> {
    let removed: i64 = hits.iter().map(|h| i64::from(h.end - h.start)).sum();
    let added = replacement.chars().count() as i64 * hits.len() as i64;
    if i64::from(total) - removed + added > i64::from(MAX_CHARS) {
        return None;
    }
    let mut at = hits.first()?.start;
    let mut chars = source.chars();
    let mut output = String::new();
    for hit in hits {
        output.extend(chars.by_ref().take((hit.start - at) as usize));
        chars.nth((hit.end - hit.start - 1) as usize)?;
        output.push_str(replacement);
        at = hit.end;
    }
    Some(output)
}

pub(super) struct Search {
    pub bar: gtk::Box,
    pub button: gtk::Button,
    field: gtk::Entry,
    exact: gtk::ToggleButton,
    expand: gtk::ToggleButton,
    replacement: gtk::Entry,
    one: gtk::Button,
    all: gtk::Button,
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
        let bar = gtk::Box::new(V, 4);
        bar.add_css_class("file-find");
        let row = gtk::Box::new(H, 3);
        bar.append(&row);
        let field = gtk::Entry::new();
        field.set_placeholder_text(Some("Find text"));
        field.set_width_chars(4);
        field.set_max_length(512);
        field.set_hexpand(true);
        row.append(&field);
        let exact = gtk::ToggleButton::with_label("Aa");
        exact.set_tooltip_text(Some("Match case"));
        let count = gtk::Label::new(None);
        count.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&count);
        // Keep the controls in place while the match count changes.
        row.append(&exact);
        let arrows = [
            icon("go-up-symbolic", "Previous match · Shift Enter"),
            icon("go-down-symbolic", "Next match · Enter"),
        ];
        for b in &arrows {
            row.append(b);
            b.set_sensitive(false);
        }
        let expand = gtk::ToggleButton::with_label("Replace");
        expand.set_tooltip_text(Some("Find and replace in Canvas · Ctrl H"));
        editor
            .bind_property("editable", &expand, "visible")
            .sync_create()
            .build();
        row.append(&expand);
        let dismiss = icon("window-close-symbolic", "Close search · Esc");
        row.append(&dismiss);
        let second = gtk::Box::new(H, 4);
        let replacement = gtk::Entry::new();
        replacement.set_placeholder_text(Some("Replace with"));
        replacement.set_tooltip_text(Some("Leave empty to remove matches"));
        replacement.set_max_length(4096);
        replacement.set_width_chars(4);
        replacement.set_hexpand(true);
        second.append(&replacement);
        let one = gtk::Button::with_label("Replace one");
        one.set_tooltip_text(Some("Replace this match · Enter"));
        let all = gtk::Button::with_label("Replace all");
        all.set_tooltip_text(Some("Replace all matches in Canvas · Undo in one step"));
        for b in [&one, &all] {
            b.set_sensitive(false);
            second.append(b);
        }
        expand
            .bind_property("active", &second, "visible")
            .sync_create()
            .build();
        bar.append(&second);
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
            exact,
            expand,
            replacement,
            one,
            all,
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
        b.place_cursor(&start);
        b.move_mark(&self.mark, &start);
        // The text view is laid out incrementally. An immediate scroll can
        // stop near the first screenful of a long newly loaded document.
        let mark = self.mark.clone();
        let ticks = Cell::new(0);
        self.editor.add_tick_callback(move |editor, _| {
            let at = b.iter_at_mark(&mark);
            if editor.buffer() != b || at.line() as usize + 1 != line || ticks.get() >= 60 {
                return glib::ControlFlow::Break;
            }
            ticks.set(ticks.get() + 1);
            let page = editor.visible_rect();
            let top = editor.line_at_y(page.y()).0.line();
            let bottom = editor.line_at_y(page.y() + page.height() - 1).0.line();
            let Some(adjustment) = editor.vadjustment() else {
                return glib::ControlFlow::Break;
            };
            let target = editor.iter_location(&at);
            let low = adjustment.lower();
            let high = (adjustment.upper() - adjustment.page_size()).max(low);
            let desired = f64::from(target.y() - page.height() / 2).clamp(low, high);
            if (top..=bottom).contains(&at.line())
                && (desired - adjustment.value()).abs() < 1.
                && ticks.get() > 2
            {
                return glib::ControlFlow::Break;
            }
            adjustment.set_value(desired);
            glib::ControlFlow::Continue
        });
        true
    }

    fn open(&self, replace: bool) {
        let opening = !self.bar.is_visible();
        self.bar.set_visible(true);
        let buffer = self.editor.buffer();
        if opening
            && let Some((a, z)) = buffer.selection_bounds()
            && z.offset() - a.offset() <= self.field.max_length()
        {
            let selected = buffer.text(&a, &z, false);
            if !selected.contains(['\n', '\r']) {
                self.field.set_text(&selected);
            }
        }
        if replace && self.editor.is_editable() {
            self.expand.set_active(true);
            if !self.field.text().is_empty() {
                self.replacement.grab_focus();
                return;
            }
        }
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
        self.count.set_tooltip_text(None);
        for b in self.arrows.iter().chain([&self.one, &self.all]) {
            b.set_sensitive(false);
        }
    }

    pub fn close(&self) {
        self.bar.set_visible(false);
        self.reset();
        self.field.set_text("");
        self.expand.set_active(false);
        self.replacement.set_text("");
        self.exact.set_active(false);
    }

    fn reveal(&self, scroll: bool) {
        let r = self.results.borrow();
        let Some(hit) = r.hits.get(r.index) else {
            return;
        };
        self.clear_tag();
        self.raise();
        self.show_count(&r);
        let b = self.editor.buffer();
        let start = b.iter_at_offset(hit.start);
        // A previous selection (especially Ctrl+A) covers GTK's match tag.
        // Keep the editable Canvas selection intact for replacement or undo.
        if !self.editor.is_editable() && b.has_selection() {
            b.place_cursor(&start);
        }
        b.apply_tag(&self.tag, &start, &b.iter_at_offset(hit.end));
        if scroll {
            let name = "preview-match";
            let mark = b
                .mark(name)
                .unwrap_or_else(|| b.create_mark(Some(name), &start, true));
            b.move_mark(&mark, &start);
            self.editor.scroll_to_mark(&mark, 0.05, true, 0.0, 0.5);
        }
    }
    fn show_count(&self, r: &Results) {
        let count = format!("{}/{}", r.index + 1, r.hits.len());
        self.count.set_text(&count);
        self.count.set_tooltip_text(Some(&count));
    }
}

fn reveal(s: &Pane, scroll: bool) {
    let f = &s.search;
    if let Some(view) = s.sheet.active() {
        let r = f.results.borrow();
        if let Some(hit) = r.hits.get(r.index) {
            f.show_count(&r);
            view.reveal(hit.start);
        }
    } else if s.pdf.pages.is_visible() {
        let r = f.results.borrow();
        if let Some(hit) = r.hits.get(r.index) {
            f.show_count(&r);
            pdf::highlight(s, *hit);
        }
    } else {
        f.reveal(scroll);
    }
}

fn navigate(s: &Pane, backward: bool) {
    s.search.results.borrow_mut().step(backward);
    reveal(s, true);
}

pub(super) fn pdf_ready(s: &Pane) {
    schedule(s, Change::Query);
}

fn focus_document(s: &Pane) {
    if let Some(view) = s.sheet.active() {
        view.focus();
    } else if s.pdf.pages.is_visible() {
        pdf::focus(s);
    } else {
        s.editor.grab_focus();
    }
}

fn replace(s: &Pane, all: bool) {
    let f = &s.search;
    if !s.editor.is_editable() || !f.expand.is_active() || !f.bar.is_mapped() || s.prompting.get() {
        return;
    }
    let r = f.results.borrow();
    let Some(current) = r.hits.get(r.index) else {
        return;
    };
    let hits = if all {
        &r.hits[..]
    } else {
        std::slice::from_ref(current)
    };
    let b = s.editor.buffer();
    let range = Span {
        start: hits[0].start,
        end: hits[hits.len() - 1].end,
    };
    let mut start = b.iter_at_offset(range.start);
    let mut end = b.iter_at_offset(range.end);
    let source = b.text(&start, &end, false);
    let new = f.replacement.text();
    let Some(output) = substitute(&source, hits, &new, b.char_count()) else {
        s.status("Result exceeds 1,048,576 characters");
        return;
    };
    let count = hits.len();
    drop(r); // Editing synchronously invalidates the search results.
    if output == source.as_str() {
        if !all {
            navigate(s, false);
        }
        s.update_actions();
        return;
    }
    f.reset();
    // GTK may append the next user action to a just-redone undo group.
    // A separate empty boundary keeps that earlier edit independently undoable.
    b.begin_user_action();
    b.end_user_action();
    b.begin_user_action();
    b.delete(&mut start, &mut end);
    if !output.is_empty() {
        b.insert(&mut start, &output);
    }
    b.place_cursor(&start);
    b.end_user_action();
    s.editor.scroll_mark_onscreen(&b.get_insert());
    s.status(&format!("Replaced {count} · Unsaved edits"));
    schedule(s, Change::Replaced(if all { 0 } else { start.offset() }));
}

#[derive(Clone, Copy)]
enum Change {
    Query,
    Editor,
    Replaced(i32),
}

fn schedule(s: &Pane, change: Change) {
    let f = &s.search;
    if !f.bar.is_visible() {
        return;
    }
    let old = f.results.borrow().index;
    f.reset();
    pdf::reset_hit(s);
    if f.field.text().is_empty() {
        return;
    }
    if s.editor.buffer().char_count() > MAX_CHARS {
        f.count.set_text("Too large");
        f.count
            .set_tooltip_text(Some("Find supports up to 1,048,576 characters"));
        return;
    }
    f.count.set_text("…");
    let ticket = f.generation.get();
    let weak = Rc::downgrade(s);
    let id = glib::timeout_add_local_once(Duration::from_millis(100), move || {
        let Some(s) = weak.upgrade() else { return };
        s.search.timer.take();
        let query = s.search.field.text();
        let exact = s.search.exact.is_active();
        let (text, query) = if let Some(view) = s.sheet.active() {
            (view.index(), query.to_string())
        } else if s.pdf.pages.is_visible() {
            let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
            if query.is_empty() {
                s.search.count.set_text("");
                return;
            }
            match pdf::index(&s) {
                Some(Ok(index)) => (index.text.clone(), query),
                Some(Err(message)) => {
                    s.search
                        .count
                        .set_text(if message.starts_with("No searchable") {
                            "No text"
                        } else {
                            "Unavailable"
                        });
                    s.search.count.set_tooltip_text(Some(message));
                    s.status(message);
                    return;
                }
                None => return,
            }
        } else {
            let b = s.editor.buffer();
            let (a, z) = b.bounds();
            (b.text(&a, &z, false), query.to_string())
        };
        glib::MainContext::default().spawn_local(async move {
            let hits = gtk::gio::spawn_blocking(move || locate(text.as_gstr(), &query, exact))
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
            for b in [&f.one, &f.all] {
                b.set_sensitive(s.editor.is_editable());
            }
            let index = match change {
                Change::Editor => old.min(hits.len() - 1),
                Change::Query => 0,
                Change::Replaced(next) => hits.partition_point(|h| h.start < next) % hits.len(),
            };
            f.results.replace(Results { index, hits });
            reveal(&s, !matches!(change, Change::Editor));
        });
    });
    f.timer.replace(Some(id));
}

pub(super) fn watch_buffer(s: &Pane, buffer: &gtk::TextBuffer) {
    let weak = Rc::downgrade(s);
    buffer.connect_changed(move |b| {
        if let Some(s) = weak.upgrade()
            && s.editor.buffer() == *b
        {
            schedule(&s, Change::Editor);
        }
    });
}

pub(super) fn connect(s: &Pane, win: &gtk::ApplicationWindow) {
    let f = &s.search;
    // The copy button is available only for loaded text documents and Canvas.
    s.copy
        .bind_property("visible", &f.button, "visible")
        .sync_create()
        .build();
    for widget in [s.copy.upcast_ref::<gtk::Widget>(), s.pdf.pages.upcast_ref()] {
        let weak = Rc::downgrade(s);
        widget.connect_visible_notify(move |_| {
            if let Some(s) = weak.upgrade() {
                if s.copy.property::<bool>("visible") || s.pdf.pages.property::<bool>("visible") {
                    s.root.add_css_class(TARGET);
                } else {
                    s.root.remove_css_class(TARGET);
                }
            }
        });
    }
    let weak = Rc::downgrade(s);
    f.bar.connect_visible_notify(move |b| {
        if !b.is_visible()
            && let Some(s) = weak.upgrade()
        {
            pdf::reset_hit(&s);
        }
    });
    click(s, &f.button, |s| {
        s.show_source();
        s.search.open(false);
    });
    click(s, &s.pdf.find, |s| s.search.open(false));
    click(s, &f.dismiss, |s| {
        s.search.close();
        focus_document(s);
    });
    for (i, b) in f.arrows.iter().enumerate() {
        click(s, b, move |s| {
            navigate(s, i == 0);
            s.search.field.grab_focus_without_selecting();
        });
    }
    for (all, button) in [(false, &f.one), (true, &f.all)] {
        click(s, button, move |s| {
            replace(s, all);
            s.search.replacement.grab_focus_without_selecting();
        });
    }
    let weak = Rc::downgrade(s);
    f.expand.connect_toggled(move |b| {
        if let Some(s) = weak.upgrade()
            && s.search.bar.is_visible()
        {
            if b.is_active() && !s.search.field.text().is_empty() {
                s.search.replacement.grab_focus();
            } else {
                s.search.field.grab_focus_without_selecting();
            }
        }
    });
    let weak = Rc::downgrade(s);
    f.exact.connect_toggled(move |_| {
        if let Some(s) = weak.upgrade() {
            schedule(&s, Change::Query);
        }
    });
    let weak = Rc::downgrade(s);
    f.field.connect_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            schedule(&s, Change::Query);
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let pass = glib::Propagation::Proceed;
        let Some(s) = weak.upgrade() else { return pass };
        let f = &s.search;
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let replace_key = key == gdk::Key::h && ctrl && !shift && s.editor.is_editable();
        let next_field = !ctrl
            && !shift
            && key == gdk::Key::Tab
            && f.expand.is_active()
            && f.field.focus_child().is_some();
        if !(f.button.is_mapped() || s.pdf.find.is_mapped())
            || (!crate::find::search_key(key, mods) && !replace_key && !next_field)
        {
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
        if replace_key
            || (ctrl && !shift && key == gdk::Key::f)
            || (key == gdk::Key::F3 && !f.bar.is_visible())
        {
            s.show_source();
            f.open(replace_key);
        } else if !f.bar.is_visible() {
            return pass;
        } else if key == gdk::Key::Escape {
            if s.pdf.pages.focus_child().is_some() {
                return pass;
            }
            f.close();
            focus_document(&s);
        } else if next_field {
            f.replacement.grab_focus();
        } else if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
            && f.replacement.focus_child().is_some()
            && !ctrl
            && !shift
        {
            replace(&s, false);
        } else if key == gdk::Key::F3
            || (matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                && (f.field.has_focus() || f.field.focus_child().is_some()))
        {
            navigate(&s, shift);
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
    fn case_sensitive_literal_matches_preserve_character_offsets() {
        let text = glib::GString::from("👍 λ [łódź] + [ŁÓDŹ]");
        assert_eq!(
            locate(text.as_gstr(), "[ŁÓDŹ]", true),
            [Span { start: 13, end: 19 }]
        );
        assert_eq!(locate(text.as_gstr(), "[ŁÓDŹ]", false).len(), 2);
        assert!(locate(text.as_gstr(), "", true).is_empty());
        assert!(locate(text.as_gstr(), ".*", true).is_empty());
    }

    #[test]
    fn replacement_is_literal_and_keeps_gaps_and_unicode_offsets() {
        let text = glib::GString::from("λ ŁÓDŹ🚲łódźłódź");
        let hits = locate(text.as_gstr(), "łódź", false);
        assert_eq!(
            substitute("ŁÓDŹ🚲łódźłódź", &hits, "$1łódź", 15).as_deref(),
            Some("$1łódź🚲$1łódź$1łódź")
        );
        assert_eq!(
            substitute("ŁÓDŹ🚲łódźłódź", &hits, "", 15).as_deref(),
            Some("🚲")
        );
        assert!(substitute("ŁÓDŹ🚲łódźłódź", &hits, "łódź!", MAX_CHARS - 2).is_none());
        assert!(substitute("ŁÓDŹ🚲łódźłódź", &hits, "łódź!", MAX_CHARS - 3).is_some());
        assert!(substitute("short", &hits, "", 5).is_none());
    }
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
