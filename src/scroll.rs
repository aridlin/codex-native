// GTK updates adjustment bounds during allocation. Corrections made inside
// that allocation may be undone by the viewport, so commit them at idle.
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

// A pixel offset in the document stops identifying the line on screen when
// older pages or delayed previews grow above it. Keep the visible row instead.
// Weak references allow removed messages (and their textures) to be released.
struct Anchor {
    row: glib::WeakRef<gtk::Widget>,
    key: Option<String>,
    offset: f64,
    width: i32,
    height: f64,
}

impl Anchor {
    fn locate(&self, rows: &gtk::Widget) -> Option<gtk::Widget> {
        if let Some(row) = self.row.upgrade()
            && row.parent().as_ref() == Some(rows)
        {
            return Some(row);
        }
        // ChatGPT rebuilds the visible window when paging backwards.
        let key = self.key.as_ref()?;
        let mut next = rows.first_child();
        while let Some(row) = next {
            if row.widget_name().as_str() == key {
                return Some(row);
            }
            next = row.next_sibling();
        }
        None
    }

    fn capture(rows: &gtk::Widget, a: &gtk::Adjustment, last: Option<&Self>) -> Option<Self> {
        let doc = rows.parent()?;
        let y = a.value();
        // Start near the previous position to avoid scanning a long chat
        // from the beginning for every step of a trackpad gesture.
        let mut row = last.and_then(|anchor| anchor.locate(rows)).or_else(|| {
            if y > end(a) / 2. {
                rows.last_child()
            } else {
                rows.first_child()
            }
        })?;
        while let Some(prev) = row.prev_sibling() {
            if row.is_mapped()
                && row
                    .compute_bounds(&doc)
                    .is_some_and(|r| f64::from(r.y()) <= y)
            {
                break;
            }
            row = prev;
        }
        loop {
            if row.is_mapped()
                && let Some(bounds) = row.compute_bounds(&doc)
                && bounds.height() > 0.
                && f64::from(bounds.y() + bounds.height()) > y
            {
                return Some(Self {
                    key: crate::transcript::row_key(&row),
                    row: row.downgrade(),
                    offset: y - f64::from(bounds.y()),
                    width: rows.width(),
                    height: f64::from(bounds.height()),
                });
            }
            row = row.next_sibling()?;
        }
    }

    fn target(&self, rows: &gtk::Widget) -> Option<f64> {
        let row = self.locate(rows)?;
        let bounds = row.compute_bounds(&rows.parent()?)?;
        if !row.is_mapped() || bounds.height() <= 0. {
            return None;
        }
        let offset = reading_offset(
            self.offset,
            self.height,
            f64::from(bounds.height()),
            self.width != rows.width(),
        );
        Some(f64::from(bounds.y()) + offset)
    }
}

// Reflow changes how many lines a paragraph occupies. Growing a live message
// at the same width must leave the line being read in place.
fn reading_offset(offset: f64, old: f64, new: f64, reflow: bool) -> f64 {
    if reflow && offset > 0. {
        (offset * new / old).round()
    } else {
        offset.min(new)
    }
}

#[derive(Default)]
struct State {
    following: Cell<bool>,
    scheduled: Cell<bool>,
    writing: Cell<bool>,
    previous_end: Cell<f64>,
    rows: glib::WeakRef<gtk::Widget>,
    anchor: RefCell<Option<Anchor>>,
    badge: glib::WeakRef<gtk::Label>,
}

#[derive(Clone)]
pub struct Follow(Rc<State>);
fn end(a: &gtk::Adjustment) -> f64 {
    (a.upper() - a.page_size()).max(a.lower())
}
fn at_end(limit: f64, value: f64) -> bool {
    limit - value <= 2.
}
impl State {
    fn resume(&self) {
        self.following.set(true);
        self.anchor.take();
        if let Some(badge) = self.badge.upgrade() {
            badge.set_visible(false);
        }
    }
    fn remember(&self, a: &gtk::Adjustment) {
        self.following.set(false);
        if let Some(rows) = self.rows.upgrade() {
            let mut last = self.anchor.borrow_mut();
            *last = Anchor::capture(&rows, a, last.as_ref());
        }
    }
    fn schedule(self: &Rc<Self>, a: &gtk::Adjustment, jump: &gtk::Button) {
        if self.scheduled.replace(true) {
            return;
        }
        let (adj, button, state) = (a.downgrade(), jump.downgrade(), self.clone());
        // A normal idle can starve behind GTK redraws during a busy stream.
        // Settle after allocation, before GTK starts the following frame.
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            state.scheduled.set(false);
            let Some(a) = adj.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let limit = end(&a);
            state.previous_end.set(limit);
            let target = if state.following.get() {
                Some(limit)
            } else {
                state
                    .anchor
                    .borrow()
                    .as_ref()
                    .and_then(|anchor| anchor.target(&state.rows.upgrade()?))
            };
            if let Some(target) = target {
                state.writing.set(true);
                a.set_value(target.clamp(a.lower(), limit));
                state.writing.set(false);
            }
            let bottom = at_end(limit, a.value());
            if !bottom {
                state.remember(&a);
            } else if target.is_some() {
                state.resume();
            }
            if let Some(b) = button.upgrade() {
                b.set_visible(!bottom);
            }
            glib::ControlFlow::Break
        });
    }
}
impl Follow {
    pub fn mount(history: &gtk::ScrolledWindow, jump: &gtk::Button) -> Self {
        let inner = Rc::new(State::default());
        if let Some(viewport) = history.child().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(false);
            if let Some(rows) = viewport.child().and_then(|stream| stream.last_child()) {
                inner.rows.set(Some(&rows));
            }
        }
        if let Some(arrow) = jump.child() {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            let badge = gtk::Label::new(None);
            badge.set_markup("<b>NEW</b>");
            badge.set_visible(false);
            inner.badge.set(Some(&badge));
            jump.set_child(Some(&line));
            line.append(&badge);
            line.append(&arrow);
        }
        inner.resume();
        let adj = history.vadjustment();
        let state = inner.clone();
        let arrow = jump.downgrade();
        adj.connect_changed(move |a| {
            if let Some(b) = arrow.upgrade() {
                state.schedule(a, &b);
            }
        });
        let state = inner.clone();
        let arrow = jump.downgrade();
        adj.connect_value_changed(move |a| {
            let limit = end(a);
            let bottom = at_end(limit, a.value());
            // GTK clamps the value when the bounds shrink. Wait for the
            // settled layout before treating that as a return to the bottom.
            if state.writing.get() || (bottom && (state.previous_end.get() - limit).abs() >= 0.5) {
                return;
            }
            if bottom {
                state.resume();
            } else {
                state.remember(a);
            }
            if let Some(b) = arrow.upgrade() {
                b.set_visible(!bottom);
            }
        });
        let state = inner.clone();
        jump.connect_clicked(move |b| {
            state.resume();
            adj.set_value(end(&adj));
            state.schedule(&adj, b);
        });
        Self(inner)
    }
    pub fn activity(&self) {
        if !self.following()
            && let Some(badge) = self.0.badge.upgrade()
        {
            badge.set_visible(true);
        }
    }
    pub fn following(&self) -> bool {
        self.0.following.get()
    }
    pub fn seek(&self) {
        self.0.anchor.take();
        self.0.following.set(false);
    }
    pub fn jump(&self, history: &gtk::ScrolledWindow, row: &gtk::Widget) {
        // Locate the message against the unscrolled document. Its offset may
        // have changed since the picker opened (older pages, media, reflow).
        let Some(document) = history
            .child()
            .and_downcast::<gtk::Viewport>()
            .and_then(|v| v.child())
        else {
            return;
        };
        let Some(origin) = row.compute_point(&document, &gtk::graphene::Point::new(0., 0.)) else {
            return;
        };
        self.seek();
        let a = history.vadjustment();
        let limit = end(&a);
        let top = f64::from(origin.y()) - (a.page_size() * 0.1).round();
        a.set_value(top.clamp(a.lower(), limit));
        if at_end(limit, a.value()) {
            self.0.resume();
        } else {
            self.0.remember(&a);
        }
    }
    pub fn bottom(&self, history: &gtk::ScrolledWindow) {
        self.0.resume();
        let a = history.vadjustment();
        a.set_value(end(&a));
        self.0.previous_end.set(end(&a));
    }
    pub fn preserve(&self, history: &gtk::ScrolledWindow) {
        self.0.remember(&history.vadjustment());
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn bottom_allows_fractional_rounding_but_not_rolled_back_lines() {
        assert!(super::at_end(530.5, 529.));
        assert!(!super::at_end(930., 910.));
    }
    #[test]
    fn reflow_scales_position_but_streams_and_margins_stay_put() {
        use super::reading_offset;
        assert_eq!(reading_offset(50., 200., 400., true), 100.);
        assert_eq!(reading_offset(50., 200., 400., false), 50.);
        assert_eq!(reading_offset(-16., 200., 400., true), -16.);
        assert_eq!(reading_offset(150., 200., 80., false), 80.);
    }
}
