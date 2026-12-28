//! Keep the confirmation scoped to the exact file and hunk being previewed.
use super::{Dialog, H, V, icons, key, press, ui};
use gtk::{gdk, glib, prelude::*};
use std::{cell::Cell, rc::Rc};

impl Dialog {
    pub(super) fn pick_hunk(self: &Rc<Self>, parent: &gtk::Window) {
        let selection = self.selected.borrow();
        let Some(s) = selection.as_ref() else { return };
        let (Some(edit), Some(hunks)) = (&s.edit, &s.hunks) else {
            return;
        };
        let count = hunks.len();
        let epoch = self.epoch.get();
        let window = gtk::Window::builder()
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .title("Review Git hunk")
            .default_width(664)
            .default_height(452)
            .build();
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(20);
        let head = gtk::Box::new(H, 8);
        let prev = icons::button("go-previous-symbolic");
        prev.set_tooltip_text(Some("Previous hunk  ·  Alt ←"));
        let next = icons::button("go-next-symbolic");
        next.set_tooltip_text(Some("Next hunk  ·  Alt →"));
        let number = ui::label("", "action");
        let Some(path) = s.path.as_deref() else {
            return;
        };
        let path = super::git::label(path);
        let filename = ui::short(&path);
        filename.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        filename.set_tooltip_text(Some(&path));
        head.append(&ui::label("GIT    /    HUNK", "section"));
        head.append(&filename);
        head.append(&prev);
        head.append(&number);
        head.append(&next);
        body.append(&head);
        let preview = gtk::Box::new(V, 0);
        preview.set_vexpand(true);
        preview.add_css_class("preview");
        let frame = press::plate(&preview, &preview, press::Style::Field);
        frame.set_vexpand(true);
        body.append(&frame);
        let note = if edit.unstaging() {
            "Remove just this change from staging. The working file stays intact."
        } else {
            "Stage just this change. Other edits and the working file stay intact."
        };
        let label = ui::label(note, "minor");
        label.set_wrap(true);
        label.set_width_chars(1);
        body.append(&label);
        let row = gtk::Box::new(H, 8);
        let cancel = key("CANCEL", press::Style::Key);
        let confirm = key(
            if edit.unstaging() {
                "UNSTAGE HUNK"
            } else {
                "STAGE HUNK"
            },
            press::Style::Primary,
        );
        row.append(&cancel);
        row.append(&ui::short(""));
        row.append(&confirm);
        body.append(&row);
        window.set_child(Some(&press::plate(&body, &body, press::Style::Paper)));
        let index = Rc::new(Cell::new(0));
        let pos = index.clone();
        let link = Rc::downgrade(self);
        let yes = confirm.clone();
        let show = Rc::new(move |i: usize| {
            let Some(d) = link.upgrade().filter(|d| d.epoch.get() == epoch) else {
                return;
            };
            let selected = d.selected.borrow();
            let Some(s) = selected.as_ref() else { return };
            let Some(parts) = s.hunks.as_ref() else {
                return;
            };
            pos.set(i);
            number.set_text(&format!("{} / {count}", i + 1));
            while let Some(w) = preview.first_child() {
                preview.remove(&w)
            }
            if let Some(review) = parts.preview(&s.raw, i) {
                preview.append(&review.widget(d.comments.clone()));
                yes.set_sensitive(true);
            } else {
                preview.append(&ui::label(
                    "Hunk too large for full review. Use Git directly.",
                    "minor",
                ));
                yes.set_sensitive(false);
            }
        });
        show(0);
        for (button, step) in [(&prev, count - 1), (&next, 1)] {
            button.set_sensitive(count > 1);
            let render = show.clone();
            let current = index.clone();
            button.connect_clicked(move |_| render((current.get() + step) % count));
        }
        let weak = window.downgrade();
        let nav = gtk::EventControllerKey::new();
        nav.set_propagation_phase(gtk::PropagationPhase::Capture);
        nav.connect_key_pressed(move |_, k, _, state| {
            if weak
                .upgrade()
                .is_some_and(|w| crate::patch::captures(&w, k))
            {
                return glib::Propagation::Proceed;
            }
            if k == gdk::Key::Escape {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
            } else if state.contains(gdk::ModifierType::ALT_MASK) {
                match k {
                    gdk::Key::Left => prev.emit_clicked(),
                    gdk::Key::Right => next.emit_clicked(),
                    _ => return glib::Propagation::Proceed,
                }
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        window.add_controller(nav);
        let weak = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        let weak = window.downgrade();
        let link = Rc::downgrade(self);
        confirm.connect_clicked(move |b| {
            if let Some(w) = weak.upgrade().filter(|w| w.is_visible())
                && b.is_sensitive()
            {
                w.close();
                if let Some(d) = link.upgrade().filter(|d| d.epoch.get() == epoch) {
                    d.apply(Some(index.get()));
                }
            }
        });
        window.present();
        cancel.grab_focus();
    }
}
