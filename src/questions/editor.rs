use crate::ui;
use gtk::{gdk, glib, prelude::*};

pub(super) const LIMIT: usize = 16_384;

// Keep masked answers in a native entry. Only the ordinary text editor
// accepts multiple lines or renders excerpts.
#[derive(Clone)]
pub(super) enum Editor {
    Secret(gtk::Entry),
    Text(gtk::TextView),
}

fn excerpt(value: &str) -> String {
    value
        .trim()
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ↵ ")
}

impl Editor {
    pub fn mount(page: &gtk::Box, label: &gtk::Label, secret: bool, choices: bool) -> Self {
        let text = label.text();
        let name = gtk::accessible::Property::Label(text.as_str());
        if secret {
            let entry = gtk::Entry::new();
            entry.set_max_length(LIMIT as i32);
            gtk::prelude::EntryExt::set_visibility(&entry, false);
            entry.set_placeholder_text(Some("Masked answer · sends to Codex"));
            entry.update_property(&[name]);
            label.set_mnemonic_widget(Some(&entry));
            page.append(&entry);
            return Self::Secret(entry);
        }
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .left_margin(8)
            .right_margin(8)
            .top_margin(4)
            .build();
        view.add_css_class("answer-edit");
        view.update_property(&[name]);
        label.set_mnemonic_widget(Some(&view));
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .min_content_height(28)
            .max_content_height(126)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        crate::text_size::composer(&scroll, &view);
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("answer-editor");
        overlay.set_child(Some(&scroll));
        let hint = ui::short(if choices {
            "Choose above or type your own answer   ·   Ctrl Shift A to focus"
        } else {
            "Type an answer"
        });
        hint.set_can_target(false);
        hint.set_margin_start(8);
        hint.set_margin_top(4);
        hint.set_valign(gtk::Align::Start);
        hint.add_css_class("minor");
        overlay.add_overlay(&hint);
        page.append(&overlay);
        let warning =
            ui::short("Answer limit is 16,384 characters. Shorten this text before adding more.");
        warning.add_css_class("error");
        warning.set_visible(false);
        page.append(&warning);
        let buffer = view.buffer();
        buffer.set_enable_undo(true);
        buffer.set_max_undo_levels(100);
        let error = warning.downgrade();
        buffer.connect_insert_text(move |b, _, incoming| {
            if incoming.chars().take(LIMIT + 1).count() + b.char_count() as usize > LIMIT {
                b.stop_signal_emission_by_name("insert-text");
                if let Some(warning) = error.upgrade() {
                    warning.set_visible(true);
                }
            }
        });
        buffer.connect_changed(move |b| {
            hint.set_visible(b.char_count() == 0);
            warning.set_visible(false);
        });
        Self::Text(view)
    }

    pub fn on_edit(&self, callback: impl Fn() + 'static) {
        match self {
            Self::Text(v) => {
                // Pasting is interaction even if the answer exceeds the limit
                // and the buffer therefore never emits a change.
                let callback = std::rc::Rc::new(callback);
                let paste = callback.clone();
                v.connect_paste_clipboard(move |_| paste());
                v.buffer().connect_changed(move |_| callback());
            }
            Self::Secret(e) => {
                e.connect_changed(move |_| callback());
            }
        }
    }

    pub fn activate(&self, callback: impl Fn() + 'static) {
        match self {
            Self::Secret(entry) => {
                entry.connect_activate(move |_| callback());
            }
            Self::Text(view) => {
                let keys = gtk::EventControllerKey::new();
                keys.set_propagation_phase(gtk::PropagationPhase::Capture);
                let buffer = view.buffer();
                keys.connect_key_pressed(move |_, key, _, mods| {
                    if key == gdk::Key::BackSpace && buffer.char_count() == 0 {
                        return glib::Propagation::Stop;
                    }
                    if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                        && !mods.contains(gdk::ModifierType::SHIFT_MASK)
                    {
                        callback();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                view.add_controller(keys);
            }
        }
    }

    pub fn choose(&self, value: &str) {
        match self {
            Self::Text(v) => {
                let b = v.buffer();
                b.begin_user_action();
                b.delete(&mut b.start_iter(), &mut b.end_iter());
                b.insert_at_cursor(value);
                b.end_user_action();
            }
            Self::Secret(e) => {
                e.set_text(value);
                e.set_position(-1);
            }
        }
    }
    pub fn focus(&self) -> bool {
        match self {
            Self::Secret(e) => e.grab_focus_without_selecting(),
            Self::Text(v) => v.grab_focus(),
        }
    }
    pub fn value(&self) -> String {
        match self {
            Self::Secret(e) => e.text().to_string(),
            Self::Text(v) => ui::content(v),
        }
    }
    pub fn ready(&self) -> bool {
        match self {
            Self::Secret(e) => !e.text().trim().is_empty(),
            Self::Text(v) => !ui::content(v).trim().is_empty(),
        }
    }
    pub fn summary(&self) -> String {
        if !self.ready() {
            return "Needs an answer".into();
        }
        match self {
            Self::Secret(_) => "Masked answer".into(),
            Self::Text(v) => excerpt(&ui::content(v)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn summary_folds_line_breaks_and_keeps_non_ascii_text() {
        assert_eq!(super::excerpt("  Notes\r\n\n ✓ Łódź "), "Notes ↵  ↵ ✓ Łódź");
    }
}
