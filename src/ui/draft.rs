//! An expanded view of the existing composer. Keep the same buffer, undo
//! history, cursor, selection, attachments and question controls in both views.
use super::*;

pub(super) struct Editor {
    pub bar: gtk::Box,
    pub button: gtk::Button,
    pub shell: gtk::Overlay,
    chat: Cell<bool>,
}

fn counter(chars: i32, lines: i32) -> String {
    let c = if chars == 1 {
        "character"
    } else {
        "characters"
    };
    let l = if lines == 1 { "line" } else { "lines" };
    format!("{lines} {l}  ·  {chars} {c}")
}

impl Editor {
    pub fn new(
        shell: gtk::Overlay,
        composer: &gtk::Box,
        input: &gtk::Overlay,
        scroll: &gtk::ScrolledWindow,
        prompt: &gtk::TextView,
        tx: &Sender,
    ) -> Self {
        let button = crate::icons::button("expand-draft");
        button.set_tooltip_text(Some("Expand draft  ·  Ctrl+Shift+Enter"));
        button.add_css_class("expand-draft");
        button.set_halign(gtk::Align::End);
        button.set_valign(gtk::Align::Center);
        button.set_margin_end(9);
        button.set_focus_on_click(false);
        // Keep Shift Tab from the prompt on the pending question. Keyboard
        // users can toggle the editor directly or from the F1 action list.
        button.set_focusable(false);
        button.update_property(&[gtk::accessible::Property::Label("Expand draft")]);
        on(&button, tx, || Event::ExpandDraft);
        input.add_overlay(&button);
        prompt.set_right_margin(38);

        let bar = gtk::Box::new(H, 12);
        bar.add_css_class("draft-heading");
        bar.set_visible(false);
        bar.append(&label("DRAFT", "section"));
        let count = label("", "minor");
        count.set_ellipsize(gtk::pango::EllipsizeMode::End);
        count.set_hexpand(true);
        bar.append(&count);
        let hint = label("Enter   New line", "minor");
        hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
        bar.append(&hint);
        let done = gtk::Button::with_label("Done  ·  Esc");
        done.set_tooltip_text(Some("Return to the conversation and keep this draft"));
        done.set_focus_on_click(false);
        on(&done, tx, || Event::ExpandDraft);
        bar.append(&done);
        composer.prepend(&bar);

        let update = move |b: &gtk::TextBuffer| {
            count.set_text(&counter(b.char_count(), b.line_count()));
        };
        let weak = bar.downgrade();
        let changed = update.clone();
        prompt.buffer().connect_changed(move |b| {
            if weak
                .upgrade()
                .is_some_and(|w| w.property::<bool>("visible"))
            {
                changed(b);
            }
        });
        let (input, scroll, prompt) = (input.downgrade(), scroll.downgrade(), prompt.downgrade());
        bar.connect_visible_notify(move |bar| {
            let (Some(input), Some(scroll), Some(prompt)) =
                (input.upgrade(), scroll.upgrade(), prompt.upgrade())
            else {
                return;
            };
            let expanded = bar.property::<bool>("visible");
            input.set_vexpand(expanded);
            scroll.set_propagate_natural_height(!expanded);
            prompt.set_right_margin(if expanded { 8 } else { 38 });
            if expanded {
                update(&prompt.buffer());
            }
        });
        Self {
            bar,
            button,
            shell,
            chat: Cell::new(false),
        }
    }
}

impl Page {
    pub fn expanded(&self) -> bool {
        self.editor.bar.property::<bool>("visible")
    }

    pub fn set_expanded(&self, expanded: bool) {
        if self.expanded() == expanded {
            return;
        }
        self.editor.bar.set_visible(expanded);
        self.editor.button.set_visible(!expanded);
        self.editor.shell.set_vexpand(expanded);
        self.show_body(self.editor.chat.get());
        if self.prompt.is_mapped() {
            self.prompt.grab_focus();
            self.prompt
                .scroll_mark_onscreen(&self.prompt.buffer().get_insert());
        }
    }

    pub(super) fn show_body(&self, chat: bool) {
        self.editor.chat.set(chat);
        let expanded = self.expanded();
        self.hero.set_visible(!chat && !expanded);
        // Unmap the transcript while covered so a completion stays unread.
        self.panel.set_visible(chat && !expanded);
        self.col.set_valign(if chat || expanded {
            gtk::Align::Fill
        } else {
            gtk::Align::Center
        });
    }
}
