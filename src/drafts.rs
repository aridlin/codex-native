//! Session-only drafts shared by the composer pages. A parked message has
//! one owner. Restoring moves it into the live editor and consumes its slot.
mod list;
mod recovery;
use crate::{Client, Conversation, Phase, attachments, budget, chat, ui, usage};
use gtk::prelude::*;
pub use list::Target;
pub use recovery::{Action, Recovery};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

const MAX_HELD: usize = 128 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct Drafts(Rc<RefCell<HashMap<Key, Saved>>>);

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    web: bool,
    id: Option<String>,
    // A real thread can move between pages. Until a thread exists, only
    // its original page may implicitly take its draft, files and setup.
    page: Option<u64>,
}
impl Key {
    fn new(web: bool, id: Option<String>, page: u64) -> Self {
        Self {
            web,
            page: id.is_none().then_some(page),
            id,
        }
    }
    fn visible(c: &Conversation, web: &chat::Web) -> Self {
        let id = if web.active { &web.id } else { &c.id };
        Self::new(web.active, id.clone(), c.tx.page)
    }
    fn current(c: &Client) -> Self {
        Self::visible(&c.active, &c.web)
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
        !self.text.trim_start().is_empty() || !self.files.is_empty() || self.proposal.is_some()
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub codex: usize,
    pub chatgpt: usize,
    pub current: bool,
    pub recovery: bool,
    pub failed: bool,
}

impl Count {
    pub fn total(self) -> usize {
        self.codex + self.chatgpt
    }
    fn add(&mut self, web: bool) {
        if web {
            self.chatgpt += 1
        } else {
            self.codex += 1
        }
    }
}

impl Drafts {
    pub fn blank_title(&self, page: u64, web: bool) -> Option<String> {
        self.0
            .borrow()
            .get(&Key::new(web, None, page))
            .filter(|s| s.content())
            .map(|s| {
                let first = s.text.trim_start().lines().next().unwrap_or("");
                if first.is_empty() {
                    if s.proposal.is_some() {
                        "Attached plan".into()
                    } else {
                        "Attachment only".into()
                    }
                } else {
                    first.chars().take(80).collect()
                }
            })
    }

    /// Closed blank tabs can hold separate Codex and ChatGPT drafts.
    /// Transfer the pair only when its original page no longer exists.
    pub fn move_blank_pair(&self, old: u64, new: u64) {
        let mut parked = self.0.borrow_mut();
        if old == new
            || [false, true]
                .iter()
                .any(|&web| parked.contains_key(&Key::new(web, None, new)))
        {
            return;
        }
        for web in [false, true] {
            if let Some(snapshot) = parked.remove(&Key::new(web, None, old)) {
                parked.insert(Key::new(web, None, new), snapshot);
            }
        }
    }

    pub fn new_chat_occupied(&self, page: u64) -> bool {
        // A budget alone is restored when navigating to New chat and can
        // safely apply to the plan. Don't replace a chosen project or text.
        self.0
            .borrow()
            .get(&Key::new(false, None, page))
            .is_some_and(|s| {
                s.content()
                    || s.setup
                        .as_ref()
                        .is_some_and(|n| !n.automatic || !n.project.is_empty())
            })
    }
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
    pub fn has(&self, web: bool, id: Option<&str>) -> bool {
        let parked = self.0.borrow();
        if let Some(id) = id {
            parked
                .get(&Key::new(web, Some(id.to_owned()), 0))
                .is_some_and(Saved::content)
        } else {
            parked
                .iter()
                .any(|(key, s)| key.web == web && key.id.is_none() && s.content())
        }
    }
    fn parked_count(&self) -> Count {
        let mut count = Count::default();
        for (key, saved) in self.0.borrow().iter() {
            if saved.content() {
                count.add(key.web);
            }
        }
        count
    }
    pub fn count(c: &Client) -> Count {
        let mut count = c.drafts.parked_count();
        count.failed = c.recovery.issue.is_some();
        count.recovery = c.recovery.enabled() && !count.failed;
        count.current = Self::editor(&c.active, &c.ui.page);
        if count.current {
            count.add(c.web.active);
        }
        for (task, page, web) in c.other_draft_pages() {
            if Self::editor(task, page) {
                count.add(web.active);
            }
        }
        count
    }
    pub fn editor(c: &Conversation, p: &ui::Page) -> bool {
        if !p.attachments.is_empty() || c.proposal.is_some() {
            return true;
        }
        if let Some(text) = p.recall.original_draft() {
            return !text.trim_start().is_empty();
        }
        // Badges update on each edit. Avoid copying a large paste here.
        let b = p.prompt.buffer();
        let start = b.start_iter();
        if start.is_end() {
            return false;
        }
        if !start.char().is_whitespace() {
            return true;
        }
        let mut at = start;
        at.forward_find_char(|ch| !ch.is_whitespace(), None::<&gtk::TextIter>)
    }
    pub fn live(c: &Client) -> bool {
        Self::editor(&c.active, &c.ui.page) || !c.ui.attachments.ready()
    }
    pub fn empty_thread(c: &Client) -> bool {
        !c.web.active && c.active.id.is_some() && c.ui.transcript.first_child().is_none()
    }
    pub fn empty_rows(&self) -> Vec<Value> {
        self.0
            .borrow()
            .iter()
            .filter_map(|(key, saved)| {
                let Key {
                    web: false,
                    id: Some(id),
                    ..
                } = key
                else {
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
        if c.active.phase != Phase::Idle || c.web.holding() {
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
        let setup = (!key.web
            && key.id.is_none()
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
            plan: !key.web && c.ui.plan.is_active(),
            proposal: c.active.proposal.clone(),
            setup,
            empty_thread: Self::empty_thread(c),
            name: c.ui.title.text().into(),
            cwd: c.active.path.clone(),
        };
        replace_editor(&c.ui.prompt, "", 0, 0);
        self.store(key, saved);
        true
    }
    fn store(&self, key: Key, saved: Saved) {
        if saved.content() || saved.plan || saved.setup.is_some() {
            self.0.borrow_mut().insert(key, saved);
        } else {
            self.0.borrow_mut().remove(&key);
        }
    }
    /// Restore only after assigning the destination product and thread. A late
    /// callback must never overwrite freshly typed text or a running turn.
    pub fn restore(&self, c: &mut Client) -> bool {
        let key = Key::current(c);
        self.restore_from(c, key) || c.restore_thread_draft()
    }
    fn restore_from(&self, c: &mut Client, key: Key) -> bool {
        let id = if c.web.active {
            &c.web.id
        } else {
            &c.active.id
        };
        if !matches!(c.active.phase, Phase::Idle | Phase::Loading)
            || c.web.holding()
            || Self::live(c)
            || key.web != c.web.active
            || &key.id != id
        {
            return false;
        }
        let parked = self.0.borrow_mut().remove(&key);
        let found = parked.is_some();
        let saved = parked.unwrap_or_default();
        if !c.active.attached {
            c.ui.browser.set_active(false);
            c.ui.mode.set_selected(0);
        }
        c.ui.plan.set_active(!key.web && saved.plan);
        c.proposal(saved.proposal);
        if key.id.is_none() {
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
            Key::new(web, id.map(str::to_owned), 1),
            Saved {
                text: text.into(),
                ..Saved::default()
            },
        );
    }
    #[test]
    fn reopening_a_blank_moves_both_products_without_overwriting_other_tabs() {
        let d = Drafts::default();
        for (page, web, value) in [(7, false, "work"), (7, true, "chat"), (9, false, "other")] {
            d.store(
                Key::new(web, None, page),
                Saved {
                    text: value.into(),
                    ..Default::default()
                },
            );
        }
        d.move_blank_pair(7, 9);
        assert_eq!(d.blank_title(9, false).as_deref(), Some("other"));
        d.move_blank_pair(7, 10);
        assert_eq!(d.blank_title(10, false).as_deref(), Some("work"));
        assert_eq!(d.blank_title(10, true).as_deref(), Some("chat"));
        assert!(d.blank_title(7, false).is_none());
        assert_eq!(d.parked_count().total(), 3);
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
        other.store(Key::new(false, Some("a".into()), 2), Saved::default());
        assert!(!d.has(false, Some("a")));
        assert!(d.has(true, Some("a")));
        assert!(d.has(false, None));
        other.clear();
        assert!(!d.has(true, Some("a")));
        assert!(!d.has(false, None));
    }
    #[test]
    fn clearing_a_blank_tab_never_drops_another_tabs_draft() {
        let d = Drafts::default();
        for web in [false, true] {
            for (page, text) in [(7, "first"), (9, "second")] {
                d.store(
                    Key::new(web, None, page),
                    Saved {
                        text: text.into(),
                        ..Default::default()
                    },
                );
            }
        }
        assert_eq!(d.parked_count().total(), 4);
        d.store(Key::new(false, None, 9), Saved::default());
        let parked = d.0.borrow();
        assert_eq!(parked.len(), 3);
        assert_eq!(parked[&Key::new(false, None, 7)].text, "first");
        assert_eq!(parked[&Key::new(true, None, 7)].text, "first");
        assert_eq!(parked[&Key::new(true, None, 9)].text, "second");
    }
    #[test]
    fn empty_threads_keep_only_the_row_until_the_draft_is_gone() {
        let drafts = Drafts::default();
        for key in [
            Key::new(false, Some("fork".into()), 1),
            Key::new(true, Some("web".into()), 1),
            Key::new(false, None, 1),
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
    fn count_only_unsent_content_and_distinguish_parked_products() {
        let d = Drafts::default();
        insert(&d, false, Some("blank"), "  \t\r\n\u{2003}");
        insert(&d, true, None, "  ");
        assert_eq!(d.parked_count().total(), 0);
        insert(&d, true, None, "  my idea");
        insert(&d, false, Some("work"), "one");
        insert(&d, true, Some("chat"), "two");
        let counts = d.parked_count();
        assert_eq!((counts.codex, counts.chatgpt), (1, 2));
        assert!(!d.has(false, Some("blank")));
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
                Key::new(false, None, 1),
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
            assert_eq!(drafts.new_chat_occupied(1), !automatic);
            assert!(!drafts.new_chat_occupied(2));
        }
    }
    #[test]
    fn plan_only_is_not_a_message_badge() {
        let d = Drafts::default();
        d.0.borrow_mut().insert(
            Key::new(false, None, 1),
            Saved {
                plan: true,
                ..Saved::default()
            },
        );
        assert!(!d.has(false, None));
        assert!(
            d.0.borrow_mut()
                .remove(&Key::new(false, None, 1))
                .unwrap()
                .plan
        );
    }
}
