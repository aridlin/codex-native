//! Compare a Canvas buffer to its initial or successfully saved snapshot.
//! Keep both versions in memory, including any unsaved private text.
mod compare;

use super::{H, Pane, V, click, gdk, gio, glib, icon, ui};
use crate::{patch, press};
use gtk::prelude::*;
use std::rc::Rc;

pub(super) fn connect(s: &Pane) {
    let changes = &s.canvases.changes;
    changes.add_css_class("canvas-changes");
    changes.set_tooltip_text(Some("Review Canvas edits  ·  Ctrl D"));
    s.status_row.insert_child_after(changes, Some(&s.info));
    s.undo
        .bind_property("visible", changes, "visible")
        .sync_create()
        .build();
    click(s, changes, show);
    // A notification can switch chats behind the modal window.
    let weak = Rc::downgrade(s);
    s.root.connect_unmap(move |_| {
        if let Some(s) = weak.upgrade()
            && let Some(w) = s.canvases.changes_window.upgrade()
        {
            w.close();
        }
    });
}

pub(super) fn show(s: &Pane) {
    if s.prompting.get() || s.saving.get() || !s.editor.is_editable() {
        return;
    }
    let Some(parent) = s.window.upgrade() else {
        return;
    };
    let Some(doc) = s.canvases.active(&s.editor.buffer()) else {
        return;
    };
    if doc.buffer.char_count() as usize > super::OPEN_LIMIT {
        s.status("Compare up to 1,048,576 characters.");
        return;
    }
    let text = ui::content(&s.editor);
    if text == *doc.baseline.borrow() {
        s.status("No changes to review.");
        return;
    }
    let before = doc.baseline.borrow().clone();
    let name = doc.name.borrow().clone();
    let window = gtk::Window::builder()
        .transient_for(&parent)
        .modal(true)
        .destroy_with_parent(true)
        .title("Canvas changes")
        .default_width(696)
        .default_height(500)
        .build();
    s.prompting.set(true);
    s.canvases.changes_window.set(Some(&window));
    let weak = Rc::downgrade(s);
    window.connect_close_request(move |_| {
        if let Some(s) = weak.upgrade() {
            s.canvases.changes_window.set(None);
            s.prompting.set(false);
        }
        glib::Propagation::Proceed
    });
    let body = gtk::Box::new(V, 8);
    body.add_css_class("preview");
    body.add_css_class("canvas-review");
    let head = gtk::Box::new(H, 10);
    head.append(&ui::label("CANVAS CHANGES   /", "section"));
    let label = ui::short(&name);
    label.set_tooltip_text(Some(&name));
    label.add_css_class("title");
    head.append(&label);
    let close = icon("window-close-symbolic", "Return to Canvas  ·  Esc");
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    head.append(&close);
    body.append(&head);
    let origin = if doc.saved.get() {
        "Since last save"
    } else {
        "Since opening"
    };
    let caption = ui::short(origin);
    caption.add_css_class("minor");
    body.append(&caption);
    let status = ui::label("Comparing the two versions…", "minor");
    status.set_wrap(true);
    status.set_vexpand(true);
    body.append(&status);
    window.set_child(Some(&press::plate(&body, &body, press::Style::Paper)));
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(window) = weak.upgrade()
            && !patch::captures(&window, key)
        {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.present();
    let weak = window.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || compare::review(&name, &before, &text))
            .await
            .unwrap_or(Err("Unable to compare the two versions."));
        if weak.upgrade().is_none_or(|w| !w.is_visible()) {
            return;
        }
        match result {
            Err(why) => status.set_text(why),
            Ok((review, coarse)) => {
                let panel = review.canvas_widget();
                body.remove(&status);
                body.append(&panel);
                let hint = if coarse {
                    "Repetitive lines grouped  ·  Ctrl F to find text"
                } else {
                    "Ctrl F to find text  ·  Alt ↑ / ↓ to move between changes"
                };
                caption.set_text(&format!("{origin}  ·  {hint}"));
                panel.child_focus(gtk::DirectionType::TabForward);
            }
        }
    });
}
