//! A patch comment becomes one undoable edit in the original conversation.
//! Paths are display labels. There is no file access, staging or submission.
use super::{H, V, reader::Reader};
use crate::{
    Client, Event, Sender, emit,
    press::{self, Style},
    prompts::Destination,
    ui,
};
use futures_channel::oneshot;
use gtk::{gdk, glib, prelude::*};
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct Target {
    tx: Sender,
    destination: Destination,
}

pub(crate) struct Insert {
    to: Destination,
    text: String,
    done: oneshot::Sender<Result<(), &'static str>>,
}

impl Client {
    pub fn comment_target(&self) -> Target {
        Target {
            tx: self.active.tx.clone(),
            destination: self.prompt_destination(),
        }
    }
    pub fn insert_review_comment(&self, Insert { to, text, done }: Insert) {
        if done.is_canceled() {
            return;
        }
        let prompt = &self.ui.prompt;
        let result = if !self.foreground || self.web.active || self.prompt_destination() != to {
            Err("The conversation changed. Copy your note before closing.")
        } else if !prompt.is_sensitive() || !prompt.is_editable() {
            Err("The composer is busy. Try again in a moment.")
        } else {
            if !prompt.is_mapped() {
                self.ui.preview.return_from_diff();
            }
            if prompt.is_mapped() {
                self.append_prompt(text);
                self.ui
                    .message("Comment added to draft  ·  Ctrl Z to undo", false);
                Ok(())
            } else {
                Err("The draft is unavailable. Copy your note before closing.")
            }
        };
        let _ = done.send(result);
    }
}

pub(super) fn lines(first: i32, end: i32, starts_line: bool) -> (usize, usize) {
    (
        first as usize,
        (end - i32::from(starts_line)).max(first) as usize,
    )
}

fn format_note(file: &str, location: &str, text: &str, note: &str) -> String {
    let mut out = format!("Review comment · {file} · {location}\n");
    for line in text.split('\n') {
        out.push_str("> ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(note.trim_end());
    out
}

fn key(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}

pub(super) fn connect(
    panel: &gtk::Box,
    top: &gtk::Box,
    menu: &gtk::DropDown,
    view: &gtk::TextView,
    reader: &Rc<Reader>,
    target: Target,
) {
    panel.add_css_class("patch-comments");
    let comment = key("COMMENT", Style::Key);
    comment.set_focus_on_click(false);
    comment.set_tooltip_text(Some(
        "Comment on the current line or selected lines  ·  Ctrl Shift M",
    ));
    top.insert_child_after(&comment, Some(menu));

    let info = ui::label("", "minor");
    info.set_wrap(true);
    info.set_width_chars(1);
    info.set_visible(false);
    panel.append(&info);
    let status = info.clone();
    view.connect_buffer_notify(move |v| {
        status.set_visible(false);
        let label = status.downgrade();
        v.buffer().connect_cursor_position_notify(move |_| {
            if let Some(label) = label.upgrade() {
                label.set_visible(false);
            }
        });
    });

    let weak = Rc::downgrade(reader);
    let weak_view = view.downgrade();
    comment.connect_clicked(move |_| {
        let (Some(r), Some(v)) = (weak.upgrade(), weak_view.upgrade()) else {
            return;
        };
        let Some(window) = v.root().and_downcast::<gtk::Window>() else {
            return;
        };
        match r.selected() {
            Ok((file, location, text)) => {
                info.set_visible(false);
                editor(&window, &info, &target, file, location, text);
            }
            Err(reason) => {
                info.set_text(reason);
                info.add_css_class("error");
                info.set_visible(true);
                v.grab_focus();
            }
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let action = comment.clone();
    keys.connect_key_pressed(move |_, k, _, state| {
        use gdk::ModifierType as M;
        if matches!(k, gdk::Key::m | gdk::Key::M)
            && state.contains(M::CONTROL_MASK | M::SHIFT_MASK)
            && !state.intersects(M::ALT_MASK | M::SUPER_MASK)
        {
            action.emit_clicked();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    panel.add_controller(keys);
    let group = gtk::gio::SimpleActionGroup::new();
    let action = gtk::gio::SimpleAction::new("comment", None);
    let weak = comment.downgrade();
    action.connect_activate(move |_, _| {
        if let Some(b) = weak.upgrade() {
            b.emit_clicked();
        }
    });
    group.add_action(&action);
    view.insert_action_group("review", Some(&group));
    let menu = gtk::gio::Menu::new();
    menu.append(Some("Comment on lines…"), Some("review.comment"));
    view.set_extra_menu(Some(&menu));
}

fn editor(
    parent: &gtk::Window,
    info: &gtk::Label,
    target: &Target,
    file: String,
    location: String,
    text: String,
) {
    let win = gtk::Window::builder()
        .title("Review comment")
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .default_width(562)
        .default_height(372)
        .build();
    win.add_css_class("chat-management-dialog");
    let body = gtk::Box::new(V, 9);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_top(15);
    body.set_margin_bottom(32);
    let head = gtk::Box::new(H, 10);
    head.append(&ui::label("COMMENT", "section"));
    let name = ui::short(&file);
    name.set_tooltip_text(Some(&file));
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    head.append(&name);
    head.append(&ui::label(&location, "section"));
    body.append(&head);

    let excerpt = gtk::TextView::builder()
        .monospace(true)
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(12)
        .top_margin(7)
        .bottom_margin(7)
        .build();
    let mut shown = super::Display::default();
    for (i, line) in text.lines().enumerate() {
        let ink = match line.as_bytes().first() {
            Some(b'+') => super::Ink::Insert,
            Some(b'-') => super::Ink::Remove,
            _ => super::Ink::Context,
        };
        shown.bands.push((ink, i as i32, i as i32 + 1));
        shown.text.push_str(line);
        shown.text.push('\n');
    }
    super::fill(&excerpt, &shown, &file);
    let sc = gtk::ScrolledWindow::builder()
        .child(&excerpt)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .min_content_height(60)
        .build();
    sc.add_css_class("patch-sample");
    sc.set_margin_start(3);
    sc.set_margin_end(9);
    sc.set_margin_top(3);
    sc.set_margin_bottom(3);
    let sample = press::plate(&sc, &sc, Style::Panel);
    sample.set_vexpand(true);
    body.append(&sample);

    let note = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(12)
        .top_margin(7)
        .bottom_margin(7)
        .accepts_tab(false)
        .build();
    note.add_css_class("prompt");
    note.update_property(&[gtk::accessible::Property::Label("Review comment")]);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&note)
        .vexpand(true)
        .min_content_height(74)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let field = press::plate(&scroll, &note, Style::Field);
    field.set_vexpand(true);
    body.append(&field);
    let status = ui::label("Ctrl Enter  ·  Add without sending", "minor");
    status.set_wrap(true);
    status.set_width_chars(1);
    body.append(&status);
    let foot = gtk::Box::new(H, 10);
    let cancel = key("CANCEL", Style::Key);
    let add = key("ADD TO DRAFT", Style::Primary);
    add.set_sensitive(false);
    foot.append(&cancel);
    foot.append(&ui::short(""));
    foot.append(&add);
    body.append(&foot);
    win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    let weak = win.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close();
        }
    });
    let send = add.downgrade();
    let hint = status.clone();
    note.buffer().connect_changed(move |b| {
        if let Some(button) = send.upgrade() {
            let long = b.char_count() > 16_384;
            button.set_sensitive(
                !long
                    && !b
                        .text(&b.start_iter(), &b.end_iter(), false)
                        .trim()
                        .is_empty(),
            );
            hint.remove_css_class("error");
            hint.set_text(if long {
                "Shorten the comment to 16,384 characters."
            } else {
                "Ctrl Enter  ·  Add without sending"
            });
        }
    });
    let weak = win.downgrade();
    let editor = note.clone();
    let target = target.clone();
    let badge = info.downgrade();
    add.connect_clicked(move |button| {
        if !button.is_sensitive() {
            return;
        }
        let Some(parent) = weak.upgrade() else { return };
        let text = format_note(&file, &location, &text, &ui::content(&editor));
        button.set_sensitive(false);
        editor.set_editable(false);
        let (done, reply) = oneshot::channel();
        emit(
            &target.tx,
            Event::ReviewComment(Insert {
                to: target.destination.clone(),
                text,
                done,
            }),
        );
        let (status, editor, badge, button) = (
            status.clone(),
            editor.clone(),
            badge.clone(),
            button.clone(),
        );
        glib::MainContext::default().spawn_local(async move {
            match reply.await.unwrap_or(Err("Unable to reach the draft.")) {
                Ok(()) => {
                    if let Some(label) = badge.upgrade() {
                        label.remove_css_class("error");
                        label.set_text("Comment added to the draft.");
                        label.set_visible(true);
                    }
                    parent.close();
                }
                Err(reason) => {
                    editor.set_editable(true);
                    button.set_sensitive(true);
                    status.add_css_class("error");
                    status.set_text(reason);
                }
            }
        });
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, m| {
        match k {
            gdk::Key::Escape => cancel.emit_clicked(),
            gdk::Key::Return | gdk::Key::KP_Enter
                if m.contains(gdk::ModifierType::CONTROL_MASK) =>
            {
                add.emit_clicked()
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    win.present();
    note.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusive_end_and_caret_keep_the_expected_lines() {
        assert_eq!(lines(1, 1, true), (1, 1));
        assert_eq!(lines(1, 2, true), (1, 1));
        assert_eq!(lines(14, 17, false), (14, 17));
    }
    #[test]
    fn comment_preserves_each_diff_prefix_and_unicode() {
        assert_eq!(
            format_note(
                "src/meadow.rs",
                "old 4 · new 4",
                "-    let old = 1;\n+    let ż = 2;",
                "Why?\nKeep this.\n"
            ),
            "Review comment · src/meadow.rs · old 4 · new 4\n> -    let old = 1;\n> +    let ż = 2;\n\nWhy?\nKeep this."
        );
    }
}
