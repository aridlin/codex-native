//! KWin's dialogparent effect can outlive a detached Wayland dialog.
//! Keep GTK's actual modal grab and transient relationship, but avoid the
//! separate xdg_dialog_v1 modal hint on this compositor.
use gtk::{gdk, prelude::*};

pub fn install() {
    if !std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|part| part.eq_ignore_ascii_case("KDE"))
    }) || !gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkWaylandDisplay")
    {
        return;
    }
    gtk::Window::toplevels().connect_items_changed(|windows, start, _, added| {
        for i in start..start + added {
            if let Some(window) = windows.item(i).and_downcast::<gtk::Window>() {
                window.connect_realize(clear_hint);
                window.connect_modal_notify(clear_hint);
            }
        }
    });
}

fn clear_hint(window: &gtk::Window) {
    if window.is_modal()
        && window.transient_for().is_some()
        && let Some(surface) = window.surface().and_downcast::<gdk::Toplevel>()
    {
        surface.set_modal(false);
    }
}
