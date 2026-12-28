// Search only the loaded text. A query is a literal, never a pattern
// supplied by the user. Match offsets remain offsets into the original text.
use gtk::{gdk, glib, graphene, pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) fn literal(query: &str) -> Option<glib::Regex> {
    if query.is_empty() {
        return None;
    }
    glib::Regex::new(
        &glib::Regex::escape_string(query),
        glib::RegexCompileFlags::CASELESS,
        glib::RegexMatchFlags::empty(),
    )
    .ok()
    .flatten()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: i32,
    pub end: i32,
}

pub(crate) fn text_matches(text: &glib::GStr, query: &str) -> Vec<Span> {
    literal(query).map_or_else(Vec::new, |pattern| matches(text, &pattern, true))
}

pub(crate) fn search_key(key: gdk::Key, mods: gdk::ModifierType) -> bool {
    matches!(
        key,
        gdk::Key::F3 | gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter
    ) || (key == gdk::Key::f && mods.contains(gdk::ModifierType::CONTROL_MASK))
}

// Pango indexes UTF-8 bytes. GtkTextBuffer indexes Unicode characters.
// Advance a single cursor so a repeated term stays linear in document size.
fn matches(text: &glib::GStr, pattern: &glib::Regex, chars: bool) -> Vec<Span> {
    let Ok(found) = pattern.match_(text, glib::RegexMatchFlags::empty()) else {
        return vec![];
    };
    let mut hits = Vec::new();
    let (mut byte, mut offset) = (0, 0);
    while found.matches() {
        let Some((start, end)) = found.fetch_pos(0) else {
            break;
        };
        let span = if chars {
            let s = text.as_str();
            let from = offset + s[byte..start as usize].chars().count() as i32;
            offset = from + s[start as usize..end as usize].chars().count() as i32;
            byte = end as usize;
            Span {
                start: from,
                end: offset,
            }
        } else {
            Span { start, end }
        };
        hits.push(span);
        if !found.next().unwrap_or(false) {
            break;
        }
    }
    hits
}

#[derive(Clone)]
enum Target {
    Label(gtk::Label, Option<gtk::Expander>),
    Code(gtk::TextView),
    Tool(gtk::Expander, usize),
}

struct Page {
    target: Target,
    spans: Vec<Span>,
    first: usize,
}

// Restore exactly the attributes owned by the original label. In particular,
// never replace a rich-text label's markup with its plain displayed text.
enum Mark {
    Label(gtk::Label, Option<pango::AttrList>, Option<gtk::Expander>),
    Code(gtk::TextBuffer, gtk::TextTag, Option<gtk::ScrolledWindow>),
    Tool(Option<Box<Mark>>, Option<gtk::Expander>),
}
impl Drop for Mark {
    fn drop(&mut self) {
        match self {
            Self::Label(label, saved, opened) => {
                label.set_attributes(saved.as_ref());
                // Reparse markup after GTK merges transient colors into its cached attributes.
                if label.uses_markup() {
                    label.set_use_markup(false);
                    label.set_use_markup(true);
                }
                if let Some(expander) = opened {
                    expander.set_expanded(false);
                }
            }
            Self::Code(buffer, tag, opened) => {
                buffer.tag_table().remove(tag);
                if let Some(scroll) = opened {
                    crate::transcript::code::restore(scroll);
                }
            }
            Self::Tool(mark, opened) => {
                mark.take();
                if let Some(e) = opened {
                    e.set_expanded(false);
                }
            }
        }
    }
}

impl Target {
    fn mark(&self, span: Span) -> Mark {
        match self {
            Self::Tool(exp, index) => {
                let opened = (!exp.is_expanded()).then(|| exp.clone());
                exp.set_expanded(true);
                let mark = crate::tool_log::view(exp, *index)
                    .filter(|view| span.end <= view.buffer().char_count())
                    .map(|view| Box::new(Self::Code(view).mark(span)));
                Mark::Tool(mark, opened)
            }
            Self::Label(label, expander) => {
                let opened = expander.as_ref().filter(|e| !e.is_expanded()).cloned();
                if let Some(e) = &opened {
                    e.set_expanded(true);
                }
                let original = label.attributes();
                let attrs = original.as_ref().and_then(|a| a.copy()).unwrap_or_default();
                for mut color in [
                    pango::AttrColor::new_background(0x8686, 0xeeee, 0x7676),
                    pango::AttrColor::new_foreground(0x0303, 0x1c1c, 0x1010),
                ] {
                    color.set_start_index(span.start as u32);
                    color.set_end_index(span.end as u32);
                    attrs.change(color);
                }
                label.set_attributes(Some(&attrs));
                Mark::Label(label.clone(), original, opened)
            }
            Self::Code(view) => {
                let b = view.buffer();
                let tag = gtk::TextTag::builder()
                    .background("#86ee76")
                    .foreground("#031c10")
                    .build();
                b.tag_table().add(&tag);
                b.apply_tag(
                    &tag,
                    &b.iter_at_offset(span.start),
                    &b.iter_at_offset(span.end),
                );
                Mark::Code(b, tag, crate::transcript::code::reveal(view))
            }
        }
    }

    fn reveal(&self, span: Span, history: &gtk::ScrolledWindow) {
        let (source, y): (&gtk::Widget, f32) = match self {
            Self::Tool(exp, index) => {
                if exp.is_expanded()
                    && let Some(view) = crate::tool_log::view(exp, *index)
                {
                    Self::Code(view).reveal(span, history);
                }
                return;
            }
            Self::Label(label, _) => {
                if !label.is_mapped() || span.end as usize > label.text().len() {
                    return;
                }
                let pos = label.layout().index_to_pos(span.start);
                let y = label.layout_offsets().1 + (pos.y() + pos.height() / 2) / pango::SCALE;
                (label.upcast_ref(), y as f32)
            }
            Self::Code(view) => {
                // Expanding a command maps the view before GTK gives it a
                // width. Scrolling at zero size can strand the text origin
                // above the viewport even when the whole output fits.
                if !view.is_mapped()
                    || view.width() <= 0
                    || view.height() <= 0
                    || span.end > view.buffer().char_count()
                {
                    return;
                }
                let iter = view.buffer().iter_at_offset(span.start);
                let r = view.iter_location(&iter);
                if let Some(v) = view.vadjustment() {
                    center(&v, f64::from(r.y() + r.height() / 2));
                }
                if let Some(h) = view.hadjustment() {
                    h.set_value((f64::from(r.x()) - h.page_size() / 4.).max(h.lower()));
                }
                let (_, y) = view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    r.x(),
                    r.y() + r.height() / 2,
                );
                (view.upcast_ref(), y as f32)
            }
        };
        // Use the unscrolled document as the coordinate system. During a
        // prepend GTK may already have the new adjustment value but still
        // expose last frame's viewport translation.
        if let Some(doc) = history
            .child()
            .and_downcast::<gtk::Viewport>()
            .and_then(|v| v.child())
            && let Some(point) = source.compute_point(&doc, &graphene::Point::new(0., y))
        {
            center(&history.vadjustment(), f64::from(point.y()));
        }
    }
}
fn center(adjustment: &gtk::Adjustment, coordinate: f64) {
    adjustment.set_value((coordinate - adjustment.page_size() / 2.).max(adjustment.lower()));
}

// Signals are connected only for the lifetime of a nonempty search. Streaming
// edits flag the index as stale without traversing the widget tree per delta.
struct Watch(glib::Object, Option<glib::SignalHandlerId>);
impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(id) = self.1.take() {
            self.0.disconnect(id);
        }
    }
}

#[derive(Default)]
struct Index {
    pages: Vec<Page>,
    count: usize,
    cursor: usize,
    mark: Option<Mark>,
    watches: Vec<Watch>,
    requested: Option<std::ops::Range<usize>>,
}
impl Index {
    fn add(&mut self, target: Target, spans: Vec<Span>) {
        if spans.is_empty() {
            return;
        }
        let first = self.count;
        self.count += spans.len();
        self.pages.push(Page {
            target,
            spans,
            first,
        });
    }

    fn selected(&self) -> Option<(Target, Span)> {
        let after = self.pages.partition_point(|p| p.first <= self.cursor);
        let page = self.pages.get(after.checked_sub(1)?)?;
        Some((
            page.target.clone(),
            *page.spans.get(self.cursor - page.first)?,
        ))
    }

    fn collect(&mut self, w: &gtk::Widget, pattern: &glib::Regex, owner: &Rc<Find>) {
        if let Some(exp) = w.downcast_ref::<gtk::Expander>() {
            if let Some(summary) = exp.label_widget() {
                self.collect(&summary, pattern, owner);
            }
            if crate::tool_log::visit(exp, |index, body| {
                let text = glib::GString::from(body);
                let spans = matches(text.as_gstr(), pattern, true);
                self.add(Target::Tool(exp.clone(), index), spans);
            }) {
                return;
            }
            let folded = !exp.is_expanded();
            if folded {
                exp.set_expanded(true);
            }
            if let Some(detail) = exp.child().and_downcast::<gtk::Label>() {
                let spans = matches(detail.text().as_gstr(), pattern, false);
                self.add(Target::Label(detail, Some(exp.clone())), spans);
            }
            if folded {
                exp.set_expanded(false);
            }
            return;
        }
        if let Some(label) = w.downcast_ref::<gtk::Label>() {
            if label.is_selectable() || label.has_css_class("task-summary") {
                let weak = Rc::downgrade(owner);
                let handler = label.connect_label_notify(move |_| {
                    if let Some(f) = weak.upgrade() {
                        f.changed();
                    }
                });
                self.watches.push(Watch(w.clone().upcast(), Some(handler)));
                let spans = matches(label.text().as_gstr(), pattern, false);
                self.add(Target::Label(label.clone(), None), spans);
            }
            return;
        }
        if let Some(view) = w.downcast_ref::<gtk::TextView>() {
            let buffer = view.buffer();
            let (start, end) = buffer.bounds();
            let spans = matches(buffer.text(&start, &end, false).as_gstr(), pattern, true);
            self.add(Target::Code(view.clone()), spans);
            return;
        }
        if w.is::<gtk::Button>() || w.is::<gtk::Video>() {
            return;
        }
        if w == owner.rows.upcast_ref::<gtk::Widget>()
            || w.parent().as_ref() == Some(owner.rows.upcast_ref())
        {
            // A streamed reply replaces its temporary label with rendered
            // prose and code without replacing the containing transcript row.
            let model = w.observe_children();
            let weak = Rc::downgrade(owner);
            let handler = model.connect_items_changed(move |_, _, _, _| {
                if let Some(f) = weak.upgrade() {
                    f.changed();
                }
            });
            self.watches.push(Watch(model.upcast(), Some(handler)));
        }
        let mut child = w.first_child();
        while let Some(node) = child {
            child = node.next_sibling();
            let first = self.count;
            self.collect(&node, pattern, owner);
            if w == owner.rows.upcast_ref::<gtk::Widget>()
                && owner
                    .destination
                    .borrow()
                    .as_ref()
                    .is_some_and(|d| d.key == node.widget_name())
            {
                self.requested = Some(first..self.count);
            }
        }
    }
}

pub struct Find {
    rows: gtk::Box,
    history: gtk::ScrolledWindow,
    prompt: gtk::TextView,
    bar: gtk::Box,
    field: gtk::Entry,
    count: gtk::Label,
    earlier: gtk::Button,
    remaining: Cell<Option<u8>>,
    destination: RefCell<Option<crate::history_search::Destination>>,
    buttons: [gtk::Button; 2],
    index: RefCell<Index>,
    typed: Cell<bool>,
    stale: Cell<Option<Instant>>,
    generation: Cell<u64>,
}
impl Find {
    pub fn seek_target(
        self: &Rc<Self>,
        query: &str,
        target: Option<crate::history_search::Destination>,
    ) {
        if query.is_empty() {
            return;
        }
        self.bar.set_visible(true);
        self.field.set_text(query);
        self.destination.replace(target);
        self.field.grab_focus();
        self.field.select_region(0, -1);
        self.typed.set(true);
        self.changed();
        // Full turns can include large patches and images. Limit automatic
        // loading and offer an explicit next page for older matches.
        self.remaining.set(Some(2));
    }
    pub fn seek_local_message(
        self: &Rc<Self>,
        query: &str,
        key: &str,
        follow: &crate::scroll::Follow,
    ) {
        self.seek_target(
            query,
            Some(crate::history_search::Destination {
                key: key.to_owned(),
                index: 0,
            }),
        );
        self.load_next(false, follow);
        // Link targets and Markdown fences may exist only in the source.
        // Reveal the right row even when no literal can be highlighted.
        if self.destination.borrow().is_none() {
            return;
        }
        let mut candidate = self.rows.first_child();
        while let Some(row) = candidate {
            candidate = row.next_sibling();
            if row.widget_name() != key {
                continue;
            }
            let follow = follow.clone();
            let generation = self.generation.get();
            let weak = Rc::downgrade(self);
            let first = Cell::new(true);
            self.history.add_tick_callback(move |history, _| {
                if weak
                    .upgrade()
                    .is_none_or(|f| f.generation.get() != generation)
                    || row.parent().is_none()
                {
                    return glib::ControlFlow::Break;
                }
                if first.replace(false) {
                    return glib::ControlFlow::Continue;
                }
                follow.jump(history, &row);
                glib::ControlFlow::Break
            });
            break;
        }
    }

    pub fn load_next(self: &Rc<Self>, has_more: bool, follow: &crate::scroll::Follow) -> bool {
        let Some(n) = self.remaining.take() else {
            if !has_more {
                self.earlier.set_visible(false);
            }
            return false;
        };
        if !self.visible() {
            return false;
        }
        follow.seek();
        self.changed();
        self.typed.set(true);
        self.refresh(0);
        if self.destination.borrow().is_some() {
            if self.index.borrow().requested.is_some() || !has_more {
                // Markdown may hide literal source (links, fences). Never
                // highlight an unrelated message as the selected occurrence.
                self.count.set_text("Not visible");
                self.earlier.set_visible(false);
                return false;
            }
        } else if self.index.borrow().count > 0 || !has_more {
            return false;
        }
        if n > 0 {
            self.remaining.set(Some(n - 1));
            self.count.set_text("Looking earlier…");
            true
        } else {
            if self.destination.borrow().is_some() {
                self.count.set_text("Try earlier");
            }
            self.earlier.set_visible(true);
            false
        }
    }
    fn changed(&self) {
        self.stale.set(Some(Instant::now()));
    }
    fn visible(&self) -> bool {
        self.bar.is_visible()
    }

    fn show(&self) {
        if !self.history.is_mapped() {
            return;
        }
        self.bar.set_visible(true);
        self.field.grab_focus();
        self.field.select_region(0, -1);
    }
    pub fn close(&self, focus: bool) {
        if !self.visible() {
            return;
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bar.set_visible(false);
        self.remaining.set(None);
        self.destination.take();
        self.earlier.set_visible(false);
        self.field.set_text("");
        self.index.replace(Index::default());
        self.stale.set(None);
        self.typed.set(false);
        self.count.set_text("");
        for b in &self.buttons {
            b.set_sensitive(false);
        }
        if focus {
            self.prompt.grab_focus();
        }
    }

    fn refresh(self: &Rc<Self>, direction: i32) {
        if !self.visible() {
            return;
        }
        let typed = self.typed.replace(false);
        let stale = self.stale.take().is_some();
        let mut index = self.index.borrow_mut();
        let was_empty = index.count == 0;
        let old = index.cursor;
        index.mark.take();
        if stale || typed {
            *index = Index::default();
            if let Some(pattern) = literal(&self.field.text()) {
                index.collect(self.rows.upcast_ref(), &pattern, self);
            }
            if !typed {
                index.cursor = old.min(index.count.saturating_sub(1));
            }
        }
        for b in &self.buttons {
            b.set_sensitive(index.count != 0);
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        if direction != 0 {
            self.destination.take();
            self.remaining.set(None);
        }
        if let Some(target) = self.destination.take() {
            let hit = index
                .requested
                .clone()
                .and_then(|mut range| range.nth(target.index));
            if let Some(hit) = hit {
                index.cursor = hit;
            } else {
                self.destination.replace(Some(target));
                self.count.set_text(if self.remaining.get().is_some() {
                    "Locating…"
                } else if self.earlier.is_visible() {
                    "Try earlier"
                } else {
                    "Not visible"
                });
                return;
            }
        }
        if index.count == 0 {
            self.count.set_text(if self.field.text().is_empty() {
                ""
            } else {
                "No matches"
            });
            return;
        }
        self.earlier.set_visible(false);
        let advance = if typed && direction > 0 { 0 } else { direction };
        index.cursor =
            (index.cursor as i64 + i64::from(advance)).rem_euclid(index.count as i64) as usize;
        self.count
            .set_text(&format!("{} / {}", index.cursor + 1, index.count));
        let Some((target, span)) = index.selected() else {
            return;
        };
        index.mark = Some(target.mark(span));
        if !typed && !was_empty && direction == 0 {
            return;
        }
        // Newly expanded disclosures and syntax widgets need a layout cycle
        // before their line positions and nested adjustments can be trusted.
        let weak = Rc::downgrade(self);
        let first = Cell::new(true);
        self.history.add_tick_callback(move |history, _| {
            if weak
                .upgrade()
                .is_none_or(|s| s.generation.get() != generation)
            {
                return glib::ControlFlow::Break;
            }
            target.reveal(span, history);
            if first.replace(false) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }
}

pub fn mount(
    window: &gtk::ApplicationWindow,
    col: &gtk::Box,
    panel: &gtk::Overlay,
    history: &gtk::ScrolledWindow,
    transcript: &gtk::Box,
    prompt: &gtk::TextView,
    older: &gtk::Button,
) -> Rc<Find> {
    thread_local! {static STYLED: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};}
    if !STYLED.with(|x| x.replace(true)) {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("find.css"));
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(window),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
    }
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    bar.add_css_class("chat-find");
    let field = gtk::Entry::new();
    field.set_placeholder_text(Some("Find in loaded messages"));
    field.set_hexpand(true);
    field.set_width_chars(12);
    field.set_icon_from_icon_name(gtk::EntryIconPosition::Primary, Some("edit-find-symbolic"));
    let count = gtk::Label::new(None);
    let earlier = gtk::Button::with_label("Earlier");
    earlier.set_tooltip_text(Some("Load the next page of earlier messages"));
    earlier.set_visible(false);
    let icon = |name: &str, tip: &str| {
        let b = crate::icons::button(name);
        b.set_tooltip_text(Some(tip));
        b
    };
    let previous = icon("go-up-symbolic", "Previous match · Shift+Enter");
    let next = icon("go-down-symbolic", "Next match · Enter");
    let close = icon("window-close-symbolic", "Close search · Esc");
    bar.append(&field);
    bar.append(&count);
    bar.append(&earlier);
    bar.append(&previous);
    bar.append(&next);
    bar.append(&close);
    bar.set_visible(false);
    col.insert_child_after(&bar, panel.prev_sibling().as_ref());
    let f = Rc::new(Find {
        rows: transcript.clone(),
        history: history.clone(),
        prompt: prompt.clone(),
        bar,
        field,
        count,
        earlier,
        remaining: Cell::new(None),
        destination: RefCell::default(),
        buttons: [previous, next],
        index: RefCell::default(),
        typed: Cell::new(false),
        stale: Cell::new(None),
        generation: Cell::new(0),
    });
    let load = older.downgrade();
    let weak = Rc::downgrade(&f);
    f.earlier.connect_clicked(move |_| {
        if let Some(load) = load
            .upgrade()
            .filter(|b| b.is_sensitive() && b.is_visible())
            && let Some(f) = weak.upgrade()
        {
            f.remaining.set(Some(0));
            f.field.grab_focus_without_selecting();
            load.emit_clicked();
        }
    });
    for (i, b) in f.buttons.iter().enumerate() {
        b.set_sensitive(false);
        let weak = Rc::downgrade(&f);
        b.connect_clicked(move |_| {
            if let Some(f) = weak.upgrade() {
                f.refresh(if i == 0 { -1 } else { 1 });
                f.field.grab_focus();
            }
        });
    }
    let weak = Rc::downgrade(&f);
    close.connect_clicked(move |_| {
        if let Some(f) = weak.upgrade() {
            f.close(true);
        }
    });
    let weak = Rc::downgrade(&f);
    panel.connect_visible_notify(move |p| {
        if !p.is_visible()
            && let Some(f) = weak.upgrade()
        {
            f.close(false);
        }
    });
    let weak = Rc::downgrade(&f);
    f.field.connect_changed(move |_| {
        if let Some(f) = weak.upgrade()
            && f.visible()
        {
            f.typed.set(true);
            f.destination.take();
            f.remaining.set(None);
            f.earlier.set_visible(false);
            f.changed();
        }
    });
    let weak = Rc::downgrade(&f);
    // Reparenting may remap the search bar before the previous tick runs.
    let ticking = Rc::new(Cell::new(false));
    f.bar.connect_map(move |_| {
        if ticking.replace(true) {
            return;
        }
        let ticking = ticking.clone();
        let weak = weak.clone();
        glib::timeout_add_local(Duration::from_millis(115), move || {
            let Some(f) = weak.upgrade().filter(|f| f.bar.is_mapped()) else {
                ticking.set(false);
                return glib::ControlFlow::Break;
            };
            if f.typed.get()
                || f.stale
                    .get()
                    .is_some_and(|t| t.elapsed() >= Duration::from_millis(220))
            {
                f.refresh(0);
            }
            glib::ControlFlow::Continue
        });
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let mounted = f.clone();
    keys.connect_key_pressed(move |controller, key, _, mods| {
        if !search_key(key, mods)
            || controller
                .widget()
                .and_downcast::<gtk::ApplicationWindow>()
                .is_some_and(|win| crate::preview::has_search_focus(&win))
        {
            return glib::Propagation::Proceed;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        if ctrl && !shift && key == gdk::Key::f && f.history.is_mapped() {
            f.show();
        } else if key == gdk::Key::F3 && f.history.is_mapped() {
            if !f.visible() {
                f.show();
            } else {
                f.refresh(if shift { -1 } else { 1 });
            }
        } else if !f.bar.is_mapped() {
            return glib::Propagation::Proceed;
        } else if key == gdk::Key::Escape {
            f.close(true);
        } else if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
            && (f.field.has_focus() || f.field.focus_child().is_some())
        {
            f.refresh(if shift { -1 } else { 1 });
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
    });
    crate::ui::Page::bind_window_keys(col, keys);
    mounted
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_matches_keep_original_byte_and_char_offsets() {
        let text = glib::GString::from("👍 ŁÓDŹ łódź");
        let p = literal("łódź").unwrap();
        assert_eq!(
            matches(text.as_gstr(), &p, false),
            vec![Span { start: 5, end: 12 }, Span { start: 13, end: 20 }]
        );
        assert_eq!(
            matches(text.as_gstr(), &p, true),
            vec![Span { start: 2, end: 6 }, Span { start: 7, end: 11 }]
        );
    }
    #[test]
    fn literal_terms_and_empty_queries() {
        let text = glib::GString::from("x [A]. a");
        assert_eq!(
            matches(text.as_gstr(), &literal("[a].").unwrap(), false),
            vec![Span { start: 2, end: 6 }]
        );
        assert!(literal("").is_none());
        assert!(matches(text.as_gstr(), &literal("no result").unwrap(), false).is_empty());
    }
}
