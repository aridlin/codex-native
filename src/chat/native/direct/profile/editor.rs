use super::*;
use crate::ui;
use gtk::Orientation::{Horizontal as H, Vertical as V};

pub struct Edit {
    notes: Notes,
    reviewed: Option<Notes>,
    persist: bool,
    dialog: glib::SendWeakRef<gtk::Window>,
    error: glib::SendWeakRef<gtk::Label>,
}

fn key(name: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(name, "action"), style);
    b
}
fn field(value: &str, name: &str) -> (gtk::TextView, gtk::Overlay) {
    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .build();
    view.update_property(&[gtk::accessible::Property::Label(name)]);
    view.buffer().set_text(value);
    view.buffer().place_cursor(&view.buffer().start_iter());
    let scroll = gtk::ScrolledWindow::builder()
        .min_content_height(144)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&view)
        .build();
    scroll.set_margin_top(3);
    scroll.set_margin_bottom(3);
    scroll.set_margin_start(4);
    scroll.set_margin_end(4);
    let framed = press::plate(&scroll, &view, Style::Field);
    (view, framed)
}
fn note(text: &str) -> gtk::Label {
    let l = ui::label(text, "minor");
    l.set_wrap(true);
    l.set_max_width_chars(55);
    l.add_css_class("plan-storage-note");
    l
}
impl Client {
    pub fn edit_profile(&mut self) {
        if !self.web.active || self.web.pending.is_some() {
            return;
        }
        let Some(d) = self.native.direct.as_mut() else {
            return;
        };
        let profile = &mut d.profile;
        let disk = match profile.read() {
            Ok(s) => s,
            Err(e) => {
                self.ui.message(e, true);
                return;
            }
        };
        let changed = disk != profile.saved;
        let current = if changed {
            disk.clone().unwrap_or_default()
        } else {
            profile.current.clone()
        };
        let dialog = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Local profile")
            .default_width(476)
            .build();
        dialog.add_css_class("chat-management-dialog");
        dialog.add_css_class("plan-profile");
        let body = gtk::Box::new(V, 9);
        body.set_margin_top(16);
        body.set_margin_bottom(16);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.append(&ui::label(
            &format!("LOCAL PROFILE    /    CHATGPT PLAN {:02}", d.index),
            "section",
        ));
        let stack = gtk::Stack::new();
        let tabs = gtk::Box::new(H, 6);
        let memory_tab = gtk::ToggleButton::new();
        let instructions_tab = gtk::ToggleButton::new();
        instructions_tab.set_group(Some(&memory_tab));
        for (tab, label) in [(&memory_tab, "Memory"), (&instructions_tab, "Instructions")] {
            tab.set_hexpand(true);
            press::key(tab.upcast_ref(), &ui::label(label, "action"), Style::Key);
            tabs.append(tab);
        }
        memory_tab.set_active(true);
        body.append(&tabs);
        let memory = gtk::Box::new(V, 8);
        let (facts, box_facts) = field(&current.memory, "Local memory");
        let enabled = gtk::CheckButton::with_label("Use memory in all chats on this plan login");
        enabled.set_active(current.enabled);
        let clear = key("Clear", Style::Danger);
        let mrow = gtk::Box::new(H, 6);
        enabled.set_hexpand(true);
        mrow.append(&enabled);
        mrow.append(&clear);
        memory.append(&note("Write or paste facts and preferences here. When enabled, these notes go to OpenAI with every message. No automatic import or learning."));
        memory.append(&box_facts);
        memory.append(&mrow);
        let instructions = gtk::Box::new(V, 8);
        let (policy, box_policy) = field(&current.instructions, "Reply instructions");
        instructions.append(&note("These instructions guide each reply. The default is written for Codex Native. Clear the field to send no app instructions."));
        instructions.append(&box_policy);
        let irow = gtk::Box::new(H, 6);
        let reset = key("Restore general chat", Style::Key);
        let empty = key("Clear", Style::Danger);
        reset.set_hexpand(true);
        irow.append(&reset);
        irow.append(&empty);
        instructions.append(&irow);
        stack.add_named(&memory, Some("memory"));
        stack.add_named(&instructions, Some("instructions"));
        body.append(&stack);
        for (button, view, text) in [
            (&reset, &policy, GENERAL),
            (&empty, &policy, ""),
            (&clear, &facts, ""),
        ] {
            let view = view.clone();
            button.connect_clicked(move |_| {
                view.buffer().set_text(text);
                view.buffer().place_cursor(&view.buffer().start_iter());
                view.grab_focus();
            });
        }
        for (b, page) in [(&memory_tab, "memory"), (&instructions_tab, "instructions")] {
            let stack = stack.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    stack.set_visible_child_name(page)
                }
            });
        }
        let persist = gtk::CheckButton::with_label("Save both on this device");
        persist.set_active(disk.is_some());
        body.append(&persist);
        let saved = disk.is_some();
        let status = note("");
        let update = move |b: &gtk::CheckButton| {
            if b.is_active() {
                "Stored as private, unencrypted text for this registration until you remove it."
            } else if saved {
                "Apply removes the saved profile and keeps these changes only until disconnect."
            } else {
                "Session only. Disconnecting or quitting clears both fields."
            }
        };
        status.set_text(update(&persist));
        let hint = status.clone();
        persist.connect_toggled(move |b| hint.set_text(update(b)));
        body.append(&status);
        let error = note("Another window updated this profile. Review both tabs.");
        error.set_visible(changed);
        error.add_css_class("profile-error");
        body.append(&error);
        let actions = gtk::Box::new(H, 8);
        let cancel = key("Cancel", Style::Key);
        let apply = key("Apply", Style::Primary);
        apply.set_hexpand(true);
        actions.append(&cancel);
        actions.append(&apply);
        body.append(&actions);
        dialog.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let weak = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close()
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(d) = weak.upgrade()
            {
                d.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
        let weak = dialog.downgrade();
        let (epoch, serial, tx) = (self.native.epoch, self.web.serial, self.active.tx.clone());
        apply.connect_clicked(move |_| {
            let notes = Notes {
                instructions: ui::content(&policy),
                memory: ui::content(&facts),
                enabled: enabled.is_active(),
            };
            if !notes.valid() {
                error.set_text("Use at most 32 KiB in each field.");
                error.set_visible(true);
                return;
            }
            let edit = Edit {
                notes,
                reviewed: disk.clone(),
                persist: persist.is_active(),
                dialog: weak.clone().into(),
                error: error.downgrade().into(),
            };
            deliver(&tx, Reply::Profile(epoch, serial, Box::new(edit)));
        });
        dialog.present();
    }
    pub fn apply_profile(&mut self, edit: Edit) {
        let Some(d) = self.native.direct.as_mut() else {
            return;
        };
        let Some(w) = edit.dialog.upgrade() else {
            return;
        };
        match d
            .profile
            .apply(edit.notes, edit.persist, edit.reviewed.as_ref())
        {
            Ok(()) => {
                w.close();
                self.tasks.sync_chat_controls = true;
                self.ui.message(
                    if d.profile.current.using_memory() {
                        "Profile applied · Memory on for this plan login."
                    } else {
                        "Profile applied · Memory off."
                    },
                    false,
                );
                self.ui.prompt.grab_focus();
            }
            Err(msg) => {
                if let Some(label) = edit.error.upgrade() {
                    label.set_text(msg);
                    label.set_visible(true);
                }
            }
        }
    }
}
