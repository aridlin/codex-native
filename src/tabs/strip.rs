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

fn destination(tabs: &[Tab], strip: &gtk::Widget, x: f64) -> Option<u64> {
    tabs.iter()
        .find(|t| {
            t.root
                .compute_bounds(strip)
                .is_some_and(|r| x < f64::from(r.x() + r.width() / 2.))
        })
        .map(|t| t.key)
}

fn highlight(tabs: &[Tab], before: Option<u64>, visible: bool) {
    for t in tabs {
        if visible && before == Some(t.key) {
            t.root.add_css_class("drop-before");
        } else {
            t.root.remove_css_class("drop-before");
        }
        t.root.remove_css_class("drop-last");
    }
    if visible
        && before.is_none()
        && let Some(last) = tabs.last()
    {
        last.root.add_css_class("drop-last");
    }
}

fn accept(tx: &Sender, widget: &gtk::Box, tabs: &Tabs) {
    // One target covers tab labels, close buttons, gaps and the empty bar.
    let target = gtk::DropTarget::new(Ticket::static_type(), gdk::DragAction::MOVE);
    let list = tabs.clone();
    target.connect_motion(move |d, x, _| {
        if let Some(strip) = d.widget() {
            let tabs = list.borrow();
            highlight(&tabs, destination(&tabs, &strip, x), true);
        }
        gdk::DragAction::MOVE
    });
    let list = tabs.clone();
    target.connect_leave(move |_| highlight(&list.borrow(), None, false));
    let list = tabs.clone();
    let tx = tx.clone();
    target.connect_drop(move |d, value, x, _| {
        let (Ok(Ticket { key, detached }), Some(strip)) = (value.get::<Ticket>(), d.widget())
        else {
            return false;
        };
        let tabs = list.borrow();
        highlight(&tabs, None, false);
        if detached {
            emit(&tx, Event::Tab(Action::Dock(key)));
        } else {
            let Some(from) = tabs.iter().position(|t| t.key == key) else {
                return false;
            };
            let before = destination(&tabs, &strip, x);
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
        widget.append(&scroll);
        let tabs = Tabs::default();
        if !detached {
            accept(tx, &widget, &tabs);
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
                        Action::Dock(key)
                    } else {
                        Action::Detach(key)
                    }),
                );
            }
        });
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
                    if let Some(row) = row.upgrade()
                        && let Some(r) = w.compute_bounds(&row)
                    {
                        let start = f64::from(r.x());
                        adj.clamp_page(start, start + f64::from(r.width()));
                    }
                    glib::ControlFlow::Break
                });
            }
        }
        self.tabs.replace(tabs);
        self.items.replace(items);
    }
}
