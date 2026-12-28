//! Inclusive, one-based fields over a fixed snapshot. Dragging in the
//! preview selects complete units using offsets from the rendered text.
use super::{Action, Event, Style, button, emit, ui};
use gtk::{Orientation::Horizontal as H, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

type Boundaries = Vec<(usize, Range<usize>)>;

pub(super) struct Bar {
    pub row: gtk::Box,
    first: gtk::Entry,
    last: gtk::Entry,
    total: gtk::Label,
    all: gtk::Button,
    pub boundaries: Rc<RefCell<Boundaries>>,
    pub pending: Rc<Cell<bool>>,
}

fn field(name: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_input_purpose(gtk::InputPurpose::Digits);
    entry.set_width_chars(5);
    entry.set_max_width_chars(5);
    // One beyond the longest valid number. An overlong paste is invalid,
    // never silently truncated to an accepted boundary.
    entry.set_max_length(6);
    entry.set_tooltip_text(Some(name));
    entry.update_property(&[gtk::accessible::Property::Label(name)]);
    gtk::prelude::EditableExt::set_alignment(&entry, 0.5);
    entry
}

fn parse(first: &str, last: &str, count: usize) -> Option<Range<usize>> {
    let number = |s: &str| {
        if s.len() > 5 || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<usize>().ok()
    };
    let start = number(first)?.checked_sub(1)?;
    let end = number(last)?;
    (start < end && end <= count).then_some(start..end)
}

fn intersect(bounds: &Boundaries, highlight: Range<usize>) -> Option<Range<usize>> {
    if highlight.is_empty() {
        return None;
    }
    let mut matched = bounds
        .iter()
        .filter(|(_, span)| span.start < highlight.end && highlight.start < span.end)
        .map(|(index, _)| *index);
    let first = matched.next()?;
    Some(first..matched.next_back().unwrap_or(first) + 1)
}

impl Bar {
    pub fn new(
        web: bool,
        id: u64,
        tx: crate::Sender,
        preview: &gtk::TextView,
        tools: &gtk::CheckButton,
        buttons: &gtk::Box,
    ) -> Self {
        let row = gtk::Box::new(H, 8);
        row.set_visible(false);
        let (unit, label, action) = if web {
            ("message", "MESSAGES", "KEEP MESSAGES")
        } else {
            ("turn", "TURNS", "KEEP TURNS")
        };
        let first = field(&format!("First {unit} to include, counting from the start"));
        let last = field(&format!("Last {unit} to include"));
        let total = ui::short("");
        total.add_css_class("minor");
        let keep = button(action, Style::Key);
        keep.set_sensitive(false);
        keep.set_tooltip_text(Some(&format!(
            "Highlight text below to keep the whole {unit}s it touches."
        )));
        let all = button("ALL", Style::Key);
        all.set_tooltip_text(Some("Restore the complete preview"));
        row.append(&ui::label(label, "section"));
        row.append(&first);
        row.append(&ui::label("to", "minor"));
        row.append(&last);
        row.append(&total);
        row.append(&keep);
        row.append(&all);

        let boundaries = Rc::new(RefCell::new(Boundaries::new()));
        let bounds = boundaries.clone();
        let buffer = preview.buffer();
        let weak = keep.downgrade();
        buffer.connect_has_selection_notify(move |b| {
            if let Some(keep) = weak.upgrade() {
                keep.set_sensitive(b.has_selection());
            }
        });
        let (a, z) = (first.clone(), last.clone());
        keep.connect_clicked(move |_| {
            if let Some((start, end)) = buffer.selection_bounds()
                && let Some(span) = intersect(
                    &bounds.borrow(),
                    start.offset() as usize..end.offset() as usize,
                )
            {
                a.set_text(&(span.start + 1).to_string());
                z.set_text(&span.end.to_string());
            } else {
                // A header or a separator alone selects no messages. Never
                // leave Copy/Save pointing at the entire previous preview.
                a.set_text("");
                z.set_text("");
            }
        });
        let pending = Rc::new(Cell::new(false));
        let invalidate = {
            let controls = buttons.downgrade();
            let pending = pending.clone();
            move || {
                // Invalidate immediately, even during a paste or a two-field
                // change. Coalesce queued updates to render the latest values.
                if !pending.replace(true)
                    && let Some(b) = controls.upgrade()
                {
                    b.set_sensitive(false);
                    emit(&tx, Event::Export(Action::Render(id)));
                }
            }
        };
        for field in [&first, &last] {
            let update = invalidate.clone();
            field.connect_changed(move |_| update());
        }
        tools.connect_toggled(move |_| invalidate());
        Self {
            row,
            first,
            last,
            total,
            all,
            boundaries,
            pending,
        }
    }

    pub fn ready(&self, n: usize) {
        let (first, last) = (self.first.clone(), self.last.clone());
        self.all.connect_clicked(move |_| {
            first.set_text("1");
            last.set_text(&n.to_string());
        });
        self.total.set_text(&format!("of {n}"));
        self.first.set_text("1");
        self.last.set_text(&n.to_string());
        self.row.set_visible(n > 1);
    }

    pub fn selected(&self, count: usize) -> Option<Range<usize>> {
        parse(&self.first.text(), &self.last.text(), count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_numbers_never_broaden_the_export() {
        for (start, end) in [
            ("", "1"),
            ("0", "1"),
            ("1", "3"),
            ("2", "1"),
            ("+1", "2"),
            ("1", "-2"),
            ("1", "000002"),
            ("1", "2x"),
        ] {
            assert_eq!(parse(start, end, 2), None);
        }
        assert_eq!(parse("1", "1", 1), Some(0..1));
        assert_eq!(parse("8", "10000", 10000), Some(7..10000));
    }

    #[test]
    fn highlight_never_includes_the_next_unselected_group() {
        let spans = vec![(3, 10..42), (5, 43..60), (6, 61..88)];
        assert_eq!(intersect(&spans, 0..10), None);
        assert_eq!(intersect(&spans, 38..43), Some(3..4));
        assert_eq!(intersect(&spans, 43..43), None);
        assert_eq!(intersect(&spans, 55..62), Some(5..7));
    }
}
