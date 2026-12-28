//! Personal reusable text. Saving is explicit and inserting always leaves
//! the result in the current composer, ready for review.
mod fields;
mod panel;
mod store;
use crate::{Client, Event, emit, remote, ui};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc};
use store::{MAX, Prompt};

#[derive(Default)]
pub struct Library {
    session: Rc<RefCell<Vec<Prompt>>>,
    dialog: glib::WeakRef<gtk::Window>,
}
impl Library {
    pub fn reset(&mut self) {
        if let Some(window) = self.dialog.upgrade() {
            window.close()
        }
        *self = Self::default();
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Destination {
    login: u64,
    page: u64,
    visit: u64,
    web: bool,
    chat: Option<String>,
}
pub struct Insert(Destination, String);

impl Client {
    pub(crate) fn prompt_destination(&self) -> Destination {
        Destination {
            login: self.login,
            page: self.active.tx.page,
            visit: self.tasks.navigation,
            web: self.web.active,
            chat: if self.web.active {
                self.web.id.clone()
            } else {
                self.active.id.clone()
            },
        }
    }
    pub fn saved_prompts(&mut self) {
        if !self.foreground {
            return;
        }
        if let Some(window) = self.prompts.dialog.upgrade().filter(|w| w.is_visible()) {
            window.present();
            return;
        }
        let path = remote::account_key(&self.identity).map(|key| {
            std::env::var_os("XDG_STATE_HOME")
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| glib::home_dir().join(".local/state"))
                .join("codex-native/prompts")
                .join(format!("{key}.json"))
        });
        let rows = if let Some(file) = &path {
            match store::load(file) {
                Ok(list) => Rc::new(RefCell::new(list)),
                Err(error) => return self.ui.message(error, true),
            }
        } else {
            self.prompts.session.clone()
        };
        let draft = (self.ui.prompt.buffer().char_count() as usize <= MAX)
            .then(|| ui::content(&self.ui.prompt))
            .filter(|s| !s.trim().is_empty() && s.len() <= MAX);
        let destination = self.prompt_destination();
        let tx = self.active.tx.clone();
        let dialog = panel::open(&self.ui.window, path, rows, draft, move |text| {
            emit(&tx, Event::InsertPrompt(Insert(destination.clone(), text)));
        });
        self.prompts.dialog.set(Some(&dialog));
    }
    pub fn insert_prompt(&self, Insert(to, raw): Insert) {
        let prompt = &self.ui.prompt;
        if !self.foreground
            || self.prompt_destination() != to
            || !prompt.is_mapped()
            || !prompt.is_editable()
            || !prompt.is_sensitive()
        {
            self.ui.message(
                "The chat changed. Reopen Saved prompts to insert here.",
                true,
            );
            return;
        }
        self.append_prompt(raw);
        self.ui
            .message("Prompt added to your draft. Ctrl Z to undo.", false);
    }

    pub(crate) fn append_prompt(&self, raw: String) {
        let prompt = &self.ui.prompt;
        let buffer = prompt.buffer();
        let text = if buffer.char_count() == 0 {
            raw
        } else {
            format!("\n\n{raw}")
        };
        self.ui.dismiss_drawer();
        buffer.begin_user_action();
        buffer.end_user_action();
        buffer.begin_user_action();
        let mut end = buffer.end_iter();
        buffer.insert(&mut end, &text);
        buffer.place_cursor(&end);
        buffer.end_user_action();
        prompt.grab_focus();
        prompt.scroll_mark_onscreen(&buffer.get_insert());
    }
}
