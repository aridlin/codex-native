//! A single transient, window-local notice for desktops without a daemon.
//! Other alerts stay in Activity. Opening this one follows its exact history
//! entry, with the same account and stale-click checks as the Activity list.
use super::{Alert, Routes};
use crate::{
    Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{glib, prelude::*};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::Duration,
};

pub(super) struct Banner {
    pub(super) serial: u64,
    row: gtk::Box,
}

impl Drop for Banner {
    fn drop(&mut self) {
        if let Some(body) = self.row.parent().and_downcast::<gtk::Box>() {
            body.remove(&self.row);
        }
    }
}

// Old timers and delayed clicks must never dismiss a newer notice.
fn dismiss(routes: &Weak<RefCell<Routes>>, serial: u64) -> bool {
    let Some(routes) = routes.upgrade() else {
        return false;
    };
    let mut routes = routes.borrow_mut();
    routes
        .banner
        .take_if(|banner| banner.serial == serial)
        .is_some()
}

impl Alert {
    pub(super) fn fallback(
        self,
        registry: &Rc<RefCell<Routes>>,
        window: &glib::WeakRef<gtk::ApplicationWindow>,
        anchor: &glib::WeakRef<gtk::Box>,
        tx: Sender,
        serial: Option<u64>,
    ) {
        let Some(window) = window.upgrade() else {
            return;
        };
        // The user may have paused while we waited for the desktop service.
        if super::snooze::blocks(self, &super::read(), super::snooze::now()) {
            return;
        }
        if !window.is_active() || !window.is_mapped() {
            self.hyprland_banner();
            return;
        }
        let Some(serial) = serial else { return };
        let Some(anchor) = anchor.upgrade() else {
            return;
        };
        let mut routes = registry.borrow_mut();
        if routes.history.target(serial).is_none()
            || routes.banner.as_ref().is_some_and(|b| b.serial >= serial)
        {
            return;
        }
        // The slot belongs to the window so switching tasks keeps the notice.
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        row.set_halign(gtk::Align::Center);
        row.set_margin_top(2);
        let (_, title, description) = self.message();
        let open = gtk::Button::new();
        press::key(
            &open,
            &ui::label(&format!("{title}  ·  Open ›"), "action"),
            Style::Primary,
        );
        open.set_tooltip_text(Some(description));
        let activity = gtk::Button::new();
        press::key(&activity, &ui::label("Activity", "action"), Style::Key);
        activity.set_tooltip_text(Some("View all alerts · Ctrl Shift X"));
        let close = gtk::Button::new();
        close.set_size_request(36, 34);
        press::key(&close, &icons::icon("window-close-symbolic"), Style::Key);
        close.set_tooltip_text(Some("Dismiss"));
        for button in [&open, &activity, &close] {
            button.set_focus_on_click(false);
            row.append(button);
        }
        let sender = tx.clone();
        activity.connect_clicked(move |_| emit(&sender, Event::Activity));
        let weak = Rc::downgrade(registry);
        open.connect_clicked(move |_| {
            if dismiss(&weak, serial) {
                emit(&tx, Event::OpenAlert(serial));
            }
        });
        let weak = Rc::downgrade(registry);
        close.connect_clicked(move |_| {
            dismiss(&weak, serial);
        });
        let weak = Rc::downgrade(registry);
        glib::timeout_add_local_once(Duration::from_secs(7), move || {
            dismiss(&weak, serial);
        });
        anchor.append(&row);
        routes.banner = Some(Banner { serial, row });
    }
}
