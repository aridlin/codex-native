//! Session-only drafts shared by the composer pages. A parked message has
//! one owner. Restoring moves it into the live editor and consumes its slot.
mod list;
mod recovery;
use crate::{Client, Phase, attachments, budget, chat, ui, usage};
use gtk::prelude::*;
pub use list::Target;
pub use recovery::{Action, Recovery};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

const MAX_HELD: usize = 128 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct Drafts(Rc<RefCell<HashMap<Key, Saved>>>);

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key(bool, Option<String>);
impl Key {
    fn current(c: &Client) -> Self {
        if c.web.active {
            Self(true, c.web.id.clone())
        } else {
            Self(false, c.active.id.clone())
        }
    }
}

struct NewChat {
    project: String,
    automatic: bool,
    limit: Option<u64>,
    reserve: Option<usage::Reserve>,
}

#[derive(Default)]
struct Saved {
    text: String,
    cursor: i32,
    anchor: i32,
    files: attachments::Snapshot,
    file_bytes: usize,
    plan: bool,
    proposal: Option<String>,
    setup: Option<NewChat>,
    // The server omits a fork before its first turn from thread/list until
    // the first send. Keep its display name and folder with the unsent draft.
    empty_thread: bool,
    name: String,
    cwd: String,
}
impl Saved {
    fn content(&self) -> bool {
        !self.text.is_empty() || !self.files.is_empty() || self.proposal.is_some()
    }
    fn bytes(&self) -> usize {
        self.text.len().saturating_add(self.file_bytes)
    }
}

fn replace_editor(view: &gtk::TextView, text: &str, cursor: i32, anchor: i32) {
    let b = view.buffer();
    // Prevent undo in a different conversation from recovering previous text.
    b.begin_irreversible_action();
    b.set_text(text);
    b.end_irreversible_action();
    let at = |n: i32| b.iter_at_offset(n.clamp(0, b.char_count()));
    b.select_range(&at(cursor), &at(anchor));
    view.scroll_mark_onscreen(&b.get_insert());
}

impl Drafts {
    pub fn new_chat_occupied(&self) -> bool {
        // A budget alone is restored when navigating to New chat and can
        // safely apply to the plan. Don't replace a chosen project or text.
        self.0.borrow().get(&Key(false, None)).is_some_and(|s| {
            s.content()
                || s.setup
                    .as_ref()
                    .is_some_and(|n| !n.automatic || !n.project.is_empty())
        })
    }
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
    pub fn forget(&self, web: bool, id: Option<&str>) {
        self.0.borrow_mut().remove(&Key(web, id.map(str::to_owned)));
    }
    pub fn has(&self, web: bool, id: Option<&str>) -> bool {
        self.0
            .borrow()
            .get(&Key(web, id.map(str::to_owned)))
            .is_some_and(Saved::content)
    }
    pub fn count(&self) -> usize {
        self.0.borrow().values().filter(|s| s.content()).count()
    }
    pub fn live(c: &Client) -> bool {
        c.ui.prompt.buffer().char_count() != 0
            || !c.ui.attachments.is_empty()
            || !c.ui.attachments.ready()
            || c.active.proposal.is_some()
    }
    pub fn empty_thread(c: &Client) -> bool {
        !c.web.active && c.active.id.is_some() && c.ui.transcript.first_child().is_none()
    }
    pub fn empty_rows(&self) -> Vec<Value> {
        self.0
            .borrow()
            .iter()
            .filter_map(|(key, saved)| {
                let Key(false, Some(id)) = key else {
                    return None;
                };
                (saved.empty_thread && saved.content())
                    .then(|| json!({"id":id, "name":saved.name, "cwd":saved.cwd}))
            })
            .collect()
    }
    fn fits(&self, bytes: usize) -> bool {
        let held = self.0.borrow().values().map(Saved::bytes).sum::<usize>();
        held.saturating_add(bytes) <= MAX_HELD
    }
    /// Call before reusing a page. An active background turn keeps its own
    /// widgets and pending callbacks until the user returns to that page.
    pub fn park(&self, c: &Client) -> bool {
        if c.active.phase != Phase::Idle || c.web.pending == Some(chat::Action::Send) {
            c.ui.message(
                "Wait for the current request before switching this chat.",
                false,
            );
            return false;
        }
        let a = &c.ui.attachments;
        if a.pending() {
            c.ui.message(
                "Finishing the paste or file read. Try switching again in a moment.",
                false,
            );
            return false;
        }
        let key = Key::current(c);
        c.ui.recall.restore_draft();
        let text = ui::content(&c.ui.prompt);
        let file_bytes = a
            .retained_bytes()
            .saturating_add(c.active.proposal.as_ref().map_or(0, String::len));
        if !self.fits(text.len().saturating_add(file_bytes)) {
            c.ui.message(
                "Drafts use 128 MiB. Send a draft or remove an attachment to switch chats.",
                true,
            );
            return false;
        }
        let setup = (!key.0
            && key.1.is_none()
            && (!c.active.automatic
                || !c.active.path.is_empty()
                || c.active.budget.limit.is_some()
                || c.active.budget.reserve.is_some()))
        .then(|| NewChat {
            project: c.active.path.clone(),
            automatic: c.active.automatic,
            limit: c.active.budget.limit,
            reserve: c.active.budget.reserve,
        });
        let b = c.ui.prompt.buffer();
        let saved = Saved {
            text,
            cursor: b.cursor_position(),
            anchor: b.iter_at_mark(&b.selection_bound()).offset(),
            files: a.take(),
            file_bytes,
            plan: !key.0 && c.ui.plan.is_active(),
            proposal: c.active.proposal.clone(),
            setup,
            empty_thread: Self::empty_thread(c),
            name: c.ui.title.text().into(),
            cwd: c.active.path.clone(),
        };
        replace_editor(&c.ui.prompt, "", 0, 0);
        if saved.content() || saved.plan || saved.setup.is_some() {
            self.0.borrow_mut().insert(key, saved);
        } else {
            self.forget(key.0, key.1.as_deref());
        }
        true
    }
    /// Restore only after assigning the destination product and thread. A late
    /// callback must never overwrite freshly typed text or a running turn.
    pub fn restore(&self, c: &mut Client) -> bool {
        if !matches!(c.active.phase, Phase::Idle | Phase::Loading)
            || c.web.pending == Some(chat::Action::Send)
            || Self::live(c)
        {
            return false;
        }
        let key = Key::current(c);
        let parked = self.0.borrow_mut().remove(&key);
        let found = parked.is_some();
        let saved = parked.unwrap_or_default();
        if !c.active.attached {
            c.ui.browser.set_active(false);
            c.ui.mode.set_selected(0);
        }
        c.ui.plan.set_active(!key.0 && saved.plan);
        c.proposal(saved.proposal);
        if key.1.is_none() {
            c.active.automatic = true;
            c.active.path.clear();
            c.active.budget = budget::Budget::draft();
            if let Some(setup) = saved.setup {
                c.active.automatic = setup.automatic;
                c.active.path = setup.project;
                c.active.budget.set(setup.limit);
                c.active.budget.reserve = setup.reserve;
            }
            c.ui.project(if c.active.automatic {
                ""
            } else {
                &c.active.path
            });
            if c.active.automatic && !c.active.path.is_empty() {
                c.ui.folder.set_tooltip_text(Some(&c.active.path));
            }
        }
        replace_editor(&c.ui.prompt, &saved.text, saved.cursor, saved.anchor);
        c.ui.attachments.restore(saved.files);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn insert(d: &Drafts, web: bool, id: Option<&str>, text: &str) {
        d.0.borrow_mut().insert(
            Key(web, id.map(str::to_owned)),
            Saved {
                text: text.into(),
                ..Saved::default()
            },
        );
    }
    #[test]
    fn products_threads_and_blank_chats_have_distinct_keys() {
        let d = Drafts::default();
        insert(&d, false, None, "new codex");
        insert(&d, false, Some("a"), "local");
        insert(&d, true, Some("a"), "web");
        assert!(d.has(false, None));
        assert!(!d.has(true, None));
        assert!(!d.has(false, Some("b")));
        let other = d.clone();
        other.forget(false, Some("a"));
        assert!(!d.has(false, Some("a")));
        assert!(d.has(true, Some("a")));
        assert!(d.has(false, None));
        other.clear();
        assert!(!d.has(true, Some("a")));
        assert!(!d.has(false, None));
    }
    #[test]
    fn empty_threads_keep_only_the_row_until_the_draft_is_gone() {
        let drafts = Drafts::default();
        for key in [
            Key(false, Some("fork".into())),
            Key(true, Some("web".into())),
            Key(false, None),
        ] {
            drafts.0.borrow_mut().insert(
                key,
                Saved {
                    text: "private".into(),
                    empty_thread: true,
                    name: "Alternate".into(),
                    cwd: "/project".into(),
                    ..Saved::default()
                },
            );
        }
        insert(&drafts, false, Some("saved"), "private");
        assert_eq!(
            drafts.empty_rows(),
            [json!({"id":"fork","name":"Alternate","cwd":"/project"})]
        );
        drafts.clear();
        assert!(drafts.empty_rows().is_empty());
    }
    #[test]
    fn capacity_counts_utf8_bytes_and_keeps_saved_entries() {
        let d = Drafts::default();
        insert(&d, false, Some("a"), "🦊");
        assert!(d.fits(MAX_HELD - 4));
        assert!(!d.fits(MAX_HELD - 3));
        assert!(d.has(false, Some("a")));
    }
    #[test]
    fn budget_only_allows_a_plan_but_explicit_folder_is_preserved() {
        let drafts = Drafts::default();
        for automatic in [false, true] {
            drafts.0.borrow_mut().insert(
                Key(false, None),
                Saved {
                    setup: Some(NewChat {
                        project: String::new(),
                        automatic,
                        limit: Some(50),
                        reserve: None,
                    }),
                    ..Saved::default()
                },
            );
            assert_eq!(drafts.new_chat_occupied(), !automatic);
        }
    }
    #[test]
    fn plan_only_is_not_a_message_badge() {
        let d = Drafts::default();
        d.0.borrow_mut().insert(
            Key(false, None),
            Saved {
                plan: true,
                ..Saved::default()
            },
        );
        assert!(!d.has(false, None));
        assert!(d.0.borrow_mut().remove(&Key(false, None)).unwrap().plan);
    }
}
