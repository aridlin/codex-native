//! Tab widgets are keyed by page, not title or position. A live title or
//! status update must not replace the drag source underneath the pointer.
use super::{Action, Item};
use crate::{
    Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{Orientation::Horizontal as H, gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

// Use a private, in-process GType. No conversation IDs, titles, draft text
// or text/uri-list payloads are exported to desktop drop destinations.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "CodexNativeTabDrag")]
struct Ticket {
    key: u64,
    detached: bool,
}

fn draggable(tx: &Sender, button: &gtk::Button, key: u64, detached: bool) {
    let source = gtk::DragSource::builder()
        .actions(gdk::DragAction::MOVE)
        .build();
    source.connect_prepare(move |_, _, _| {
        Some(gdk::ContentProvider::for_value(
            &Ticket { key, detached }.to_value(),
        ))
    });
    // Some X11 setups send Escape to the window during a drag, without
    // cancelling it. Listen only for the lifetime of this gesture.
    let escape = gtk::EventControllerKey::new();
    escape.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = source.downgrade();
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(s) = weak.upgrade()
            && s.drag().is_some()
        {
            s.drag_cancel();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    let keys = escape.clone();
    source.connect_drag_begin(move |s, _| {
        if let Some(b) = s.widget() {
            s.set_icon(Some(&gtk::WidgetPaintable::new(Some(&b))), 24, 15);
            if let Some(w) = b.root().and_downcast::<gtk::Window>() {
                w.add_controller(keys.clone());
            }
        }
    });
    source.connect_drag_end(move |s, _, _| {
        if let Some(w) = escape.widget() {
            w.remove_controller(&escape);
        }
        s.set_icon(gdk::Paintable::NONE, 0, 0);
    });
    // Empty space produces NoTarget, followed by drag-end(delete=false).
    // Only the former signifies tear-out. Escape and errors are not moves.
    let send = tx.clone();
    source.connect_drag_cancel(move |_, _, reason| {
        if detached || reason != gdk::DragCancelReason::NoTarget {
            return false;
        }
        emit(&send, Event::Tab(Action::Detach(key)));
        true
    });
    button.add_controller(source);
}

struct Tab {
    key: u64,
    root: gtk::Overlay,
    face: gtk::Stack,
    select: gtk::Button,
    product: gtk::Stack,
    title: gtk::Label,
    status: gtk::Label,
}

impl Tab {
    fn new(tx: &Sender, key: u64, detached: bool) -> Self {
        let root = gtk::Overlay::new();
        root.set_hexpand(detached);
        root.add_css_class("chat-tab");
        let body = gtk::Box::new(H, 0);
        let face = gtk::Stack::new();
        face.set_can_target(false);
        for (name, style) in [("plain", Style::Key), ("selected", Style::Primary)] {
            face.add_named(
                &press::plate(&gtk::Box::new(H, 0), &body, style),
                Some(name),
            );
        }
        root.set_child(Some(&face));
        root.add_overlay(&body);
        root.set_measure_overlay(&body, true);

        let select = gtk::Button::new();
        select.set_focus_on_click(false);
        select.set_hexpand(true);
        select.add_css_class("tab-select");
        let line = gtk::Box::new(H, 6);
        let product = gtk::Stack::new();
        for name in ["product-codex", "product-chat"] {
            product.add_named(&icons::icon(name), Some(name));
        }
        line.append(&product);
        let title = ui::short("");
        // A scroller allocates natural widths. Bound the label so a growing
        // draft cannot push its badge and close button past the viewport.
        if !detached {
            title.set_max_width_chars(12);
        }
        title.add_css_class("tab-name");
        line.append(&title);
        let status = ui::label("", "tab-status");
        line.append(&status);
        select.set_child(Some(&line));
        body.append(&select);
        draggable(tx, &select, key, detached);
        if !detached {
            let tx2 = tx.clone();
            select.connect_clicked(move |_| emit(&tx2, Event::Tab(Action::Select(key))));
            let close = icons::button("window-close-symbolic");
            close.add_css_class("tab-close");
            close.set_tooltip_text(Some("Close tab"));
            close.set_focus_on_click(false);
            let tx2 = tx.clone();
            close.connect_clicked(move |_| emit(&tx2, Event::Tab(Action::Close(key))));
            body.append(&close);
            let middle = gtk::GestureClick::new();
            middle.set_button(2);
            let tx2 = tx.clone();
            middle.connect_released(move |_, _, _, _| emit(&tx2, Event::Tab(Action::Close(key))));
            root.add_controller(middle);
        }
        Self {
            key,
            root,
            face,
            select,
            product,
            title,
            status,
        }
    }

    fn refresh(&self, item: &Item, active: bool, detached: bool) {
        let title = if item.title.is_empty() {
            "New chat"
        } else {
            &item.title
        };
        self.title.set_text(title);
        self.status.set_text(item.status);
        self.status.set_visible(!item.status.is_empty());
        self.product.set_visible_child_name(if item.web {
            "product-chat"
        } else {
            "product-codex"
        });
        self.face
            .set_visible_child_name(if active { "selected" } else { "plain" });
        for (class, show) in [("current", active), ("unread", item.unread && !active)] {
            if show {
                self.root.add_css_class(class);
            } else {
                self.root.remove_css_class(class);
            }
        }
        let hint = if detached {
            "Drag to the main tab bar to dock"
        } else {
            "Drag to reorder or move to a new window"
        };
        self.select
            .set_tooltip_text(Some(&format!("{title}\n{hint}")));
        if !detached {
            self.root
                .set_width_request(if item.status.is_empty() { 166 } else { 218 });
        }
    }
}

type Tabs = Rc<RefCell<Vec<Tab>>>;

// Use the full tab rectangles in the drop target's coordinate space. GTK
// includes the viewport translation here, even for partially clipped tabs.
fn insertion(bounds: impl Iterator<Item = (u64, f32, f32)>, x: f64) -> (Option<u64>, i32) {
    let mut end = 0.0_f32;
    for (key, left, width) in bounds {
        if x < f64::from(left + width / 2.) {
            return (Some(key), left.round() as i32);
        }
        end = left + width;
    }
    (None, end.round() as i32)
}

fn destination(tabs: &[Tab], strip: &gtk::Widget, x: f64) -> (Option<u64>, i32) {
    let bounds = tabs.iter().filter_map(|t| {
        let r = t.root.compute_bounds(strip)?;
        Some((t.key, r.x(), r.width()))
    });
    insertion(bounds, x)
}

// Paint over the viewport, so an insertion at a clipped edge remains
// visible. No per-tab CSS changes or animation while the pointer hovers.
fn marker(
    widget: &gtk::Box,
    scroll: &gtk::ScrolledWindow,
) -> impl Fn(Option<i32>) + Clone + 'static {
    let layer = gtk::Overlay::new();
    layer.set_child(Some(scroll));
    let mark = gtk::DrawingArea::new();
    mark.set_can_target(false);
    layer.add_overlay(&mark);
    widget.append(&layer);
    let position = Rc::new(Cell::new(None::<i32>));
    let paint = position.clone();
    mark.set_draw_func(move |_, c, width, height| {
        let Some(x) = paint.get() else { return };
        let x = f64::from(x.clamp(6, (width - 6).max(6)));
        let h = f64::from(height);
        // Pixel-stepped ivory tips, dark keyline and orange spine.
        c.set_source_rgb(0.01, 0.11, 0.06);
        c.rectangle(x - 3., 0., 6., h);
        let _ = c.fill();
        c.set_source_rgb(1., 0.67, 0.41);
        c.rectangle(x - 2., 0., 4., h);
        let _ = c.fill();
        c.set_source_rgb(0.96, 0.95, 0.85);
        for (i, half) in [6., 4., 2.].into_iter().enumerate() {
            let y = i as f64 * 2.;
            c.rectangle(x - half, y, half * 2., 2.);
            c.rectangle(x - half, h - y - 2., half * 2., 2.);
        }
        let _ = c.fill();
    });
    move |x| {
        if position.replace(x) != x {
            mark.queue_draw();
        }
    }
}

fn accept(tx: &Sender, widget: &gtk::Box, scroll: &gtk::ScrolledWindow, tabs: &Tabs) {
    // One target covers tab labels, close buttons, gaps and the empty bar.
    let target = gtk::DropTarget::new(Ticket::static_type(), gdk::DragAction::MOVE);
    let highlight = marker(widget, scroll);
    let list = tabs.clone();
    let show = highlight.clone();
    target.connect_motion(move |d, x, _| {
        if let Some(strip) = d.widget() {
            show(Some(destination(&list.borrow(), &strip, x).1));
        }
        gdk::DragAction::MOVE
    });
    let hide = highlight.clone();
    target.connect_leave(move |_| hide(None));
    let list = tabs.clone();
    let tx = tx.clone();
    target.connect_drop(move |d, value, x, _| {
        highlight(None);
        let (Ok(Ticket { key, detached }), Some(strip)) = (value.get::<Ticket>(), d.widget())
        else {
            return false;
        };
        let tabs = list.borrow();
        let (before, _) = destination(&tabs, &strip, x);
        if detached {
            emit(&tx, Event::Tab(Action::Dock { key, before }));
        } else {
            let Some(from) = tabs.iter().position(|t| t.key == key) else {
                return false;
            };
            if before != Some(key) && before != tabs.get(from + 1).map(|t| t.key) {
                emit(&tx, Event::Tab(Action::Move { key, before }));
            }
        }
        true
    });
    widget.add_controller(target);
}

pub(super) struct Strip {
    pub(super) widget: gtk::Box,
    tx: Sender,
    detached: bool,
    row: gtk::Box,
    scroll: gtk::ScrolledWindow,
    action: gtk::Button,
    active: Rc<Cell<Option<u64>>>,
    tabs: Tabs,
    items: RefCell<Vec<Item>>,
}

impl Strip {
    pub(super) fn new(tx: &Sender, detached: bool) -> Self {
        let widget = gtk::Box::new(H, 6);
        widget.add_css_class("chat-strip");
        let row = gtk::Box::new(H, 0);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&row)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let tabs = Tabs::default();
        if detached {
            widget.append(&scroll);
        } else {
            accept(tx, &widget, &scroll, &tabs);
            let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            let adj = scroll.hadjustment();
            wheel.connect_scroll(move |s, _, dy| {
                if s.current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK)
                    || adj.upper() <= adj.page_size()
                {
                    return glib::Propagation::Proceed;
                }
                let unit = if s.unit() == gdk::ScrollUnit::Surface {
                    1.
                } else {
                    110.
                };
                adj.set_value(adj.value() + dy * unit);
                glib::Propagation::Stop
            });
            scroll.add_controller(wheel);
        }
        let active = Rc::new(Cell::new(None));
        let action = gtk::Button::new();
        press::key(
            &action,
            &ui::label(if detached { "DOCK" } else { "DETACH" }, "tab-action"),
            Style::Key,
        );
        action.set_tooltip_text(Some(if detached {
            "Return to main window"
        } else {
            "Move the selected chat into a new window"
        }));
        let send = tx.clone();
        let selected = active.clone();
        action.connect_clicked(move |_| {
            if let Some(key) = selected.get() {
                emit(
                    &send,
                    Event::Tab(if detached {
                        Action::Dock { key, before: None }
                    } else {
                        Action::Detach(key)
                    }),
                );
            }
        });
        if !detached {
            let overview = icons::button("go-down-symbolic");
            overview.set_tooltip_text(Some("Search open and recently closed tabs  ·  F10"));
            overview.set_focus_on_click(false);
            let send = tx.clone();
            overview.connect_clicked(move |_| emit(&send, Event::Tab(Action::Overview)));
            widget.append(&overview);
        }
        widget.append(&action);
        Self {
            widget,
            tx: tx.clone(),
            detached,
            row,
            scroll,
            action,
            active,
            tabs,
            items: RefCell::default(),
        }
    }

    fn scroll_to(tab: &gtk::Overlay, row: &gtk::Box, adj: &gtk::Adjustment) {
        if let Some(r) = tab.compute_bounds(row) {
            let start = f64::from(r.x());
            adj.clamp_page(start, start + f64::from(r.width()));
        }
    }

    pub(super) fn reveal(&self, key: u64) {
        if let Some(tab) = self.tabs.borrow().iter().find(|t| t.key == key) {
            Self::scroll_to(&tab.root, &self.row, &self.scroll.hadjustment());
        }
    }

    pub(super) fn sync(&self, items: Vec<Item>, active: u64) {
        let selected = items
            .iter()
            .find(|item| item.key == active)
            .map(|item| item.key);
        let changed = self.active.replace(selected) != selected;
        if !changed && *self.items.borrow() == items {
            return;
        }
        self.action.set_sensitive(selected.is_some());
        let mut old = self.tabs.take();
        let mut tabs = Vec::<Tab>::new();
        for item in &items {
            let tab = if let Some(i) = old.iter().position(|t| t.key == item.key) {
                old.remove(i)
            } else {
                let t = Tab::new(&self.tx, item.key, self.detached);
                self.row.append(&t.root);
                t
            };
            let prev = tabs.last().map(|t| &t.root);
            if tab.root.prev_sibling().as_ref() != prev.map(|w| w.upcast_ref()) {
                self.row.reorder_child_after(&tab.root, prev);
            }
            tab.refresh(item, item.key == active, self.detached);
            tabs.push(tab);
        }
        for tab in old {
            self.row.remove(&tab.root);
        }
        if !self.detached
            && let Some(index) = tabs.iter().position(|t| t.key == active)
        {
            // A badge (notably DRAFT on first input) also widens the tab.
            // Recheck the active bounds if it or a preceding tab changed
            // size, without undoing a manual scroll on every text update.
            let previous = self.items.borrow();
            if changed
                || previous.get(index).is_none_or(|t| t.key != active)
                || previous
                    .iter()
                    .zip(&items)
                    .take(index + 1)
                    .any(|(old, new)| old.status.is_empty() != new.status.is_empty())
            {
                let row = self.row.downgrade();
                let adj = self.scroll.hadjustment();
                let first = Cell::new(true);
                tabs[index].root.add_tick_callback(move |w, _| {
                    if first.take() {
                        return glib::ControlFlow::Continue;
                    }
                    if let Some(row) = row.upgrade() {
                        Self::scroll_to(w, &row, &adj);
                    }
                    glib::ControlFlow::Break
                });
            }
        }
        self.tabs.replace(tabs);
        self.items.replace(items);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn left_and_right_halves_target_the_indicated_gap() {
        let at = |x| {
            super::insertion(
                [(1, 0., 166.), (7, 166., 218.), (2, 384., 166.)].into_iter(),
                x,
            )
        };
        assert_eq!(at(26.), (Some(1), 0));
        assert_eq!(at(82.9), (Some(1), 0));
        assert_eq!(at(83.), (Some(7), 166));
        assert_eq!(at(222.), (Some(7), 166));
        assert_eq!(at(276.), (Some(2), 384));
        assert_eq!(at(520.), (None, 550));
        assert_eq!(at(680.), (None, 550));
    }

    #[test]
    fn scrolled_viewport_uses_translated_midpoints() {
        let at = |x| {
            super::insertion(
                [(1, -270., 166.), (7, -104., 218.), (2, 114., 166.)].into_iter(),
                x,
            )
        };
        assert_eq!(at(1.), (Some(7), -104));
        assert_eq!(at(6.), (Some(2), 114));
        assert_eq!(at(196.), (Some(2), 114));
        assert_eq!(at(198.), (None, 280));
    }
}
