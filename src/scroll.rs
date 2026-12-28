// Treat following the newest line as a reader decision. GTK changes the
// adjustment bounds during allocation, including after a streamed label or a
// deferred texture changes size. Moving the adjustment inside that allocation
// can be undone by the viewport. Commit once GTK has finished the layout.
use gtk::{glib, prelude::*};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
struct State {
    following: Cell<bool>,
    scheduled: Cell<bool>,
    writing: Cell<bool>,
    previous_end: Cell<f64>,
    restore: Cell<Option<(f64, f64)>>,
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
    fn schedule(self: &Rc<Self>, a: &gtk::Adjustment, jump: &gtk::Button) {
        if self.scheduled.replace(true) {
            return;
        }
        let (adj, button, state) = (a.downgrade(), jump.downgrade(), self.clone());
        glib::idle_add_local_once(move || {
            state.scheduled.set(false);
            let Some(a) = adj.upgrade() else { return };
            let limit = end(&a);
            state.previous_end.set(limit);
            let target = if let Some((height, offset)) = state.restore.take() {
                Some((offset + a.upper() - height).clamp(a.lower(), limit))
            } else if state.following.get() {
                Some(limit)
            } else {
                None
            };
            if let Some(target) = target {
                state.writing.set(true);
                a.set_value(target);
                state.writing.set(false);
            }
            if let Some(b) = button.upgrade() {
                b.set_visible(!at_end(limit, a.value()));
            }
        });
    }
}
impl Follow {
    pub fn mount(history: &gtk::ScrolledWindow, jump: &gtk::Button) -> Self {
        if let Some(viewport) = history.child().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(false);
        }
        let inner = Rc::new(State::default());
        inner.following.set(true);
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
            if !state.writing.get() && state.restore.get().is_none() {
                // Bounds can change before or after value-changed. A layout
                // update by itself must never unpin the reader.
                if bottom || (state.previous_end.get() - limit).abs() < 0.5 {
                    state.following.set(bottom);
                }
            }
            if let Some(b) = arrow.upgrade() {
                b.set_visible(!bottom);
            }
        });
        let state = inner.clone();
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let watch = adj.downgrade();
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(a) = watch.upgrade() {
                if dy < 0. && a.value() > a.lower() {
                    state.following.set(false);
                } else if dy > 0. && at_end(end(&a), a.value()) {
                    state.following.set(true);
                }
            }
            glib::Propagation::Proceed
        });
        history.add_controller(scroll);
        let state = inner.clone();
        jump.connect_clicked(move |b| {
            state.restore.set(None);
            state.following.set(true);
            adj.set_value(end(&adj));
            state.schedule(&adj, b);
        });
        Self(inner)
    }
    pub fn following(&self) -> bool {
        self.0.following.get()
    }
    pub fn seek(&self) {
        self.0.restore.set(None);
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
        self.0.following.set(at_end(limit, a.value()));
    }
    pub fn bottom(&self, history: &gtk::ScrolledWindow) {
        self.0.restore.set(None);
        self.0.following.set(true);
        let a = history.vadjustment();
        a.set_value(end(&a));
        self.0.previous_end.set(end(&a));
    }
    pub fn preserve(&self, history: &gtk::ScrolledWindow) {
        let adj = history.vadjustment();
        self.0.restore.set(Some((adj.upper(), adj.value())));
        self.0.following.set(false);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn bottom_allows_fractional_rounding_but_not_rolled_back_lines() {
        assert!(super::at_end(530.5, 529.));
        assert!(!super::at_end(930., 910.));
    }
}
