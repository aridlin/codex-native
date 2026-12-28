//! A tab owns a conversation routing key, never a cloned backend thread.
pub(crate) mod picker;
mod strip;

use crate::{
    Event, Sender, app_icon, emit,
    press::{self, Style},
    ui,
};
use gtk::{gdk, glib, prelude::*};
use strip::Strip;

#[derive(Clone, PartialEq)]
pub(crate) struct Item {
    pub(crate) key: u64,
    pub(crate) title: String,
    pub(crate) status: &'static str,
    pub(crate) web: bool,
    pub(crate) unread: bool,
}

pub enum Action {
    New,
    Overview,
    Reopen(Option<u64>),
    Open(String),
    Select(u64),
    Number(u8),
    Close(u64),
    Discard(u64, String),
    Move { key: u64, before: Option<u64> },
    Detach(u64),
    Dock { key: u64, before: Option<u64> },
}

pub struct Bar(Strip);
impl Bar {
    pub fn new(tx: &Sender) -> Self {
        let strip = Strip::new(tx, false);
        strip.widget.set_visible(false);
        Self(strip)
    }
    pub fn widget(&self) -> &gtk::Box {
        &self.0.widget
    }
    pub(crate) fn reveal(&self, key: u64) {
        self.0.reveal(key);
    }
    pub(crate) fn sync(&self, items: Vec<Item>, active: u64, show: bool) {
        self.0.widget.set_visible(show);
        self.0.sync(if show { items } else { Vec::new() }, active);
    }
}

pub fn middle_click(line: &gtk::Box, tx: &Sender, key: String) {
    let click = gtk::GestureClick::new();
    click.set_button(2);
    let tx = tx.clone();
    click.connect_released(move |_, _, _, _| emit(&tx, Event::Tab(Action::Open(key.clone()))));
    line.add_controller(click);
}

// Ctrl+Shift+T belongs to background terminals. Git worktrees own Ctrl+T
// only in the Git changes dialog.
pub fn shortcut(tx: &Sender, key: u64, k: gdk::Key, m: gdk::ModifierType) -> bool {
    use gdk::ModifierType as M;
    let mods = m & (M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
    if mods.is_empty() && k == gdk::Key::F10 {
        emit(tx, Event::Tab(Action::Overview));
        return true;
    }
    if mods == (M::ALT_MASK | M::SHIFT_MASK) && matches!(k, gdk::Key::t | gdk::Key::T) {
        emit(tx, Event::Tab(Action::Reopen(None)));
        return true;
    }
    if !m.contains(M::CONTROL_MASK) || m.intersects(M::ALT_MASK | M::SUPER_MASK) {
        return false;
    }
    let shift = m.contains(M::SHIFT_MASK);
    let action = match k {
        gdk::Key::t if !shift => Action::New,
        gdk::Key::W | gdk::Key::w if key != 0 => Action::Dock { key, before: None },
        gdk::Key::W | gdk::Key::w if shift => Action::Detach(0),
        gdk::Key::w => Action::Close(0),
        _ if key == 0 && !shift => match k.to_unicode() {
            Some(digit @ '1'..='9') => Action::Number(digit as u8 - b'0'),
            _ => return false,
        },
        _ => return false,
    };
    emit(tx, Event::Tab(action));
    true
}

pub(crate) fn numbered(order: &[u64], digit: u8) -> Option<u64> {
    match digit {
        1..=8 => order.get(usize::from(digit - 1)),
        9 => order.last(),
        _ => None,
    }
    .copied()
}

pub(crate) struct Host {
    pub(crate) window: gtk::ApplicationWindow,
    strip: Strip,
    body: gtk::Box,
    head: gtk::Box,
}

impl Host {
    pub(crate) fn new(parent: &gtk::ApplicationWindow, page: &ui::Page, tx: &Sender) -> Self {
        use gtk::Orientation::{Horizontal as H, Vertical as V};
        let key = tx.page;
        let window = gtk::ApplicationWindow::builder()
            .application(&parent.application().expect("application window"))
            .title("Codex Native")
            .default_width(parent.width().clamp(650, 1120))
            .default_height(parent.height().clamp(460, 820))
            .build();
        app_icon::mount(&window);
        let head = gtk::Box::new(H, 8);
        head.add_css_class("masthead");
        head.append(&page.header);
        head.append(&gtk::WindowControls::new(gtk::PackType::End));
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&press::plate(&head, &head, Style::Header)));
        window.set_titlebar(Some(&handle));
        let strip = Strip::new(tx, true);
        let body = gtk::Box::new(V, 0);
        body.append(&strip.widget);
        let pane = gtk::Box::new(V, 0);
        pane.add_css_class("workspace");
        pane.set_vexpand(true);
        pane.set_valign(gtk::Align::Fill);
        pane.append(&page.col);
        body.append(&pane);
        body.append(&page.footer);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let layout = page.layout.clone();
        window.connect_realize(move |w| {
            let Some(surface) = w.surface() else { return };
            let update = layout.clone();
            surface.connect_layout(move |_, width, height| update(width, height));
            layout(surface.width(), surface.height());
        });
        let send = tx.clone();
        window.connect_close_request(move |_| {
            emit(&send, Event::Tab(Action::Dock { key, before: None }));
            glib::Propagation::Stop
        });
        let send = tx.clone();
        window.connect_is_active_notify(move |w| {
            if w.is_active() {
                emit(&send, Event::Viewed)
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let send = tx.clone();
        keys.connect_key_pressed(move |_, k, _, m| {
            if shortcut(&send, key, k, m) {
                return glib::Propagation::Stop;
            }
            let command = match k {
                gdk::Key::F2 => Event::Dictate,
                gdk::Key::F4 => Event::Progress,
                gdk::Key::F7 => Event::Approvals,
                gdk::Key::A
                    if m.contains(
                        gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
                    ) =>
                {
                    Event::FocusAnswer
                }
                gdk::Key::I
                    if m.contains(
                        gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
                    ) =>
                {
                    Event::Adjust(crate::model_picker::Action::Open)
                }
                gdk::Key::Return | gdk::Key::KP_Enter
                    if m.contains(
                        gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
                    ) =>
                {
                    Event::ExpandDraft
                }
                _ => return glib::Propagation::Proceed,
            };
            emit(&send, command);
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        window.present();
        page.prompt.grab_focus();
        Self {
            window,
            strip,
            head,
            body,
        }
    }
    pub(crate) fn refresh(&self, item: Item) {
        let key = item.key;
        let title = format!("{} · Codex Native", item.title);
        if self.window.title().as_deref() != Some(&title) {
            self.window.set_title(Some(&title));
        }
        self.strip.sync(vec![item], key);
    }
    pub(crate) fn release(&self, page: &ui::Page) {
        self.head.remove(&page.header);
        self.body.remove(&page.footer);
        if let Some(pane) = page.col.parent().and_downcast::<gtk::Box>() {
            pane.remove(&page.col);
        }
        self.window.destroy();
    }
}

// A returning window has already released its page. If the neighbor was
// closed while the event was queued, keep the page at the end of the strip.
pub(crate) fn insert(order: &mut Vec<u64>, key: u64, before: Option<u64>) {
    let target = before
        .and_then(|id| order.iter().position(|&k| k == id))
        .unwrap_or(order.len());
    order.insert(target, key);
}

pub(crate) fn reorder(order: &mut Vec<u64>, key: u64, before: Option<u64>) {
    if before == Some(key) || before.is_some_and(|id| !order.contains(&id)) {
        return;
    }
    let Some(pos) = order.iter().position(|&id| id == key) else {
        return;
    };
    order.remove(pos);
    insert(order, key, before);
}

#[cfg(test)]
mod tests {
    #[test]
    fn shortcuts_follow_the_visible_order_and_nine_always_selects_last() {
        let order = [54, 7, 3, 5, 6, 8, 2, 1, 4, 33];
        assert_eq!(super::numbered(&order, 1), Some(54));
        assert_eq!(super::numbered(&order, 8), Some(1));
        assert_eq!(super::numbered(&order, 9), Some(33));
        assert_eq!(super::numbered(&order[..2], 9), Some(7));
        assert_eq!(super::numbered(&order[..2], 3), None);
        assert_eq!(super::numbered(&order, 0), None);
        assert_eq!(super::numbered(&[], 9), None);
    }

    #[test]
    fn dock_anchors_to_a_live_neighbor_or_appends() {
        let mut order = vec![5, 7];
        super::insert(&mut order, 9, Some(5));
        super::insert(&mut order, 2, Some(7));
        assert_eq!(order, [9, 5, 2, 7]);
        super::insert(&mut order, 3, None);
        super::insert(&mut order, 4, Some(23));
        assert_eq!(order, [9, 5, 2, 7, 3, 4]);
    }

    #[test]
    fn reorder_refuses_stale_drops_and_keeps_stable_keys() {
        let mut order = vec![5, 7, 2];
        for (from, to) in [(7, Some(7)), (5, Some(19)), (42, None)] {
            super::reorder(&mut order, from, to);
            assert_eq!(order, [5, 7, 2]);
        }
        super::reorder(&mut order, 2, Some(5));
        assert_eq!(order, [2, 5, 7]);
        super::reorder(&mut order, 5, None);
        assert_eq!(order, [2, 7, 5]);
    }
}
