//! Per-composer, memory-only prompt history. It never writes to the clipboard,
//! submits a turn, or loads a file. A navigation session is a stable snapshot,
//! so arriving messages and older result pages cannot move the user's cursor.
use gtk::{gdk, glib, prelude::*};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

const COUNT: usize = 100;
const BYTES: usize = 1024 * 1024;
const SINGLE: usize = 128 * 1024;

#[derive(Default)]
struct Log {
    // Most recent at the front. Snapshots share the underlying strings.
    entries: VecDeque<Rc<str>>,
    bytes: usize,
}

impl Log {
    fn push(&mut self, text: &str, older: bool) {
        if text.len() > SINGLE || text.trim().is_empty() || text.contains('\0') {
            return;
        }
        let edge = if older {
            self.entries.back()
        } else {
            self.entries.front()
        };
        if edge.is_some_and(|s| s.as_ref() == text) {
            return;
        }
        while self.entries.len() >= COUNT || self.bytes + text.len() > BYTES {
            if older {
                return;
            }
            self.bytes -= self.entries.pop_back().unwrap().len();
        }
        self.bytes += text.len();
        if older {
            self.entries.push_back(text.into());
        } else {
            self.entries.push_front(text.into());
        }
    }

    fn item(&mut self, item: &Value, older: bool) {
        if let Some(text) = user_text(item) {
            self.push(&text, older);
        }
    }

    fn page(&mut self, turns: &[Value], more: bool) {
        if !more {
            *self = Self::default();
        }
        // Server pages run newest turn first, oldest item first within a turn.
        for turn in turns {
            let Some(items) = turn["items"].as_array() else {
                continue;
            };
            for item in items.iter().rev() {
                if self.entries.len() >= COUNT || self.bytes >= BYTES {
                    return;
                }
                self.item(item, true);
            }
        }
    }
}

// Codex uses userMessage for several automatic steering notices as well.
// Never offer these to the composer as if the user had typed them.
pub(crate) fn generated(text: &str) -> bool {
    let s = text.trim_start();
    [
        "I approved a single retry of the deferred ",
        "The previous request is still awaiting a decision. Skip it for now",
        "This chat has reached its configured usage limit.",
        "PLEASE IMPLEMENT THIS PLAN:",
        "<environment_context>",
        "<permissions instructions>",
        "<user_instructions>",
        "<turn_aborted>",
        "<system-reminder>",
        "<proposed_plan>",
        "<send_user_message_question_reply>",
        "<user_message_question_reply>",
        "<goal_objective>",
        "# AGENTS.md instructions for ",
    ]
    .iter()
    .any(|prefix| s.starts_with(prefix))
}

pub(crate) fn visible(v: &Value) -> bool {
    [v, &v["metadata"]].into_iter().all(|obj| {
        obj["visibility"] != "hidden"
            && obj["visible"] != false
            && [
                "hidden",
                "isHidden",
                "is_hidden",
                "isHiddenFromConversation",
                "isVisuallyHiddenFromConversation",
                "is_hidden_from_conversation",
                "is_visually_hidden_from_conversation",
            ]
            .iter()
            .all(|key| obj[*key] != true)
    })
}

// Only plain input text. The composer appends files inside the first text
// field; other clients can hide payloads in byte-range placeholder spans.
// Never rely on a filename or payload parsing correctly to redact these.
fn user_text(item: &Value) -> Option<String> {
    if !matches!(
        item["type"].as_str(),
        Some("userMessage" | "steeringUserMessage")
    ) || !visible(item)
    {
        return None;
    }
    let mut result = String::new();
    for piece in item["content"].as_array()? {
        if piece["type"] != "text" || !visible(piece) {
            continue;
        }
        let text = piece["text"].as_str()?;
        let mut end = text
            .split_once("\n\n<codex-file>")
            .map_or(text.len(), |(body, _)| body.len());
        for key in ["text_elements", "textElements"] {
            if piece[key].is_null() {
                continue;
            }
            for span in piece[key].as_array()? {
                let start = usize::try_from(span["byteRange"]["start"].as_u64()?).ok()?;
                if !text.is_char_boundary(start) {
                    return None;
                }
                end = end.min(start);
            }
        }
        let plain = &text[..end];
        if plain.trim().is_empty() || generated(plain) || plain.contains("<codex-file>") {
            continue;
        }
        if result.len() + plain.len() > SINGLE {
            return None;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(plain);
    }
    (!result.is_empty()).then_some(result)
}

// Branches have turn boundaries, not item boundaries. A steering message is
// part of an existing turn and must never be treated as its opening prompt.
pub(crate) fn edit_text(item: &Value) -> Option<String> {
    if item["type"] != "userMessage" {
        return None;
    }
    let text = user_text(item)?;
    editable(&text).then_some(text)
}

pub(crate) fn editable(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= SINGLE
        && !text.contains('\0')
        && !generated(text)
        && !text.contains("<codex-file>")
        && !text
            .trim_start()
            .starts_with("# Files mentioned by the user:")
}

struct Draft {
    text: String,
    caret: i32,
    anchor: i32,
}
impl Draft {
    fn read(b: &gtk::TextBuffer) -> Self {
        Self {
            text: b.text(&b.start_iter(), &b.end_iter(), false).into(),
            caret: b.cursor_position(),
            anchor: b.iter_at_mark(&b.selection_bound()).offset(),
        }
    }
}

struct Navigation {
    draft: Draft,
    history: VecDeque<Rc<str>>,
    index: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Move {
    Older,
    Newer,
    Restore,
}

#[derive(Default)]
struct Memory {
    log: Log,
    nav: Option<Navigation>,
    prepared: Option<(u64, usize)>,
}

impl Memory {
    fn navigate(&mut self, direction: Move, current: impl FnOnce() -> Draft) -> Option<Draft> {
        match direction {
            Move::Older => {
                if let Some(nav) = self.nav.as_mut() {
                    nav.index = (nav.index + 1).min(nav.history.len() - 1);
                } else if !self.log.entries.is_empty() {
                    self.nav = Some(Navigation {
                        draft: current(),
                        history: self.log.entries.clone(),
                        index: 0,
                    });
                }
            }
            Move::Newer if self.nav.as_ref()?.index > 0 => self.nav.as_mut()?.index -= 1,
            _ => return self.nav.take().map(|n| n.draft),
        }
        let nav = self.nav.as_ref()?;
        let text = nav.history[nav.index].to_string();
        let end = text.chars().count() as i32;
        Some(Draft {
            text,
            caret: end,
            anchor: end,
        })
    }
}

// Identify a server-prepared plan without retaining a second copy of it.
fn fingerprint(text: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

#[derive(Clone)]
pub struct Recall(Rc<State>);
struct State {
    prompt: glib::WeakRef<gtk::TextView>,
    memory: RefCell<Memory>,
    replacing: Cell<bool>,
}

impl Recall {
    pub fn new(prompt: &gtk::TextView) -> Self {
        let state = Rc::new(State {
            prompt: prompt.downgrade(),
            memory: RefCell::default(),
            replacing: Cell::new(false),
        });
        let weak = Rc::downgrade(&state);
        prompt.buffer().connect_changed(move |_| {
            // Editing a recalled prompt makes it a new working draft. GTK's
            // grouped undo still lets the user recover the original text.
            if let Some(s) = weak.upgrade()
                && !s.replacing.get()
            {
                s.memory.borrow_mut().nav = None;
            }
        });
        Self(state)
    }
    pub fn reset(&self) {
        *self.0.memory.borrow_mut() = Memory::default();
    }
    pub fn history(&self, turns: &[Value], more: bool) {
        self.0.memory.borrow_mut().log.page(turns, more);
    }
    pub fn item(&self, item: &Value) {
        self.0.memory.borrow_mut().log.item(item, false);
    }
    pub fn web(&self, messages: &[Value]) {
        let mut log = Log::default();
        for m in messages.iter().rev() {
            if log.entries.len() >= COUNT {
                break;
            }
            if m["role"] == "user"
                && visible(m)
                && let Some(s) = m["text"].as_str()
            {
                log.push(s, true);
            }
        }
        self.0.memory.borrow_mut().log = log;
    }
    pub fn prepared(&self, combined: &str, extra: &str) {
        let offset = if !extra.trim().is_empty() && combined.ends_with(extra) {
            combined.len() - extra.len()
        } else {
            combined.len()
        };
        self.0.memory.borrow_mut().prepared = Some((fingerprint(combined), offset));
    }
    pub fn submitted(&self, text: &str) {
        let mut memory = self.0.memory.borrow_mut();
        if let Some((hash, start)) = memory.prepared
            && fingerprint(text) == hash
        {
            memory.prepared = None;
            if let Some(extra) = text.get(start..) {
                memory.log.push(extra, false);
            }
        } else {
            memory.log.push(text, false);
        }
    }
    /// Merely browsing sent prompts must never persist them as new drafts.
    pub fn original_draft(&self) -> Option<String> {
        self.0
            .memory
            .borrow()
            .nav
            .as_ref()
            .map(|n| n.draft.text.clone())
    }
    pub fn restore_draft(&self) {
        if let Some(view) = self.0.prompt.upgrade() {
            self.go(&view, Move::Restore);
        }
    }
    /// Called only by the prompt's capture controller, after its completion
    /// popups. Ordinary arrows stay available for editing multiline text.
    pub fn handle(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        use gdk::{Key, ModifierType as M};
        if !matches!(key, Key::Up | Key::Down | Key::Escape) {
            return false;
        }
        let Some(view) = self.0.prompt.upgrade() else {
            return false;
        };
        if !view.is_editable() || !view.is_sensitive() {
            return false;
        }
        let b = view.buffer();
        let mods = mods & !M::LOCK_MASK;
        let direction = if mods == M::ALT_MASK {
            match key {
                Key::Up => Move::Older,
                Key::Down => Move::Newer,
                _ => return false,
            }
        } else if mods.is_empty() {
            let browsing = self.0.memory.borrow().nav.is_some();
            match key {
                Key::Escape if browsing => Move::Restore,
                Key::Up
                    if b.char_count() == 0
                        || (browsing && !b.has_selection() && b.cursor_position() == 0) =>
                {
                    Move::Older
                }
                Key::Down
                    if browsing && !b.has_selection() && b.cursor_position() == b.char_count() =>
                {
                    Move::Newer
                }
                _ => return false,
            }
        } else {
            return false;
        };
        self.go(&view, direction)
    }

    fn go(&self, view: &gtk::TextView, direction: Move) -> bool {
        // A held arrow at the oldest prompt must not flood GTK's undo stack.
        if direction == Move::Older
            && self
                .0
                .memory
                .borrow()
                .nav
                .as_ref()
                .is_some_and(|nav| nav.index + 1 == nav.history.len())
        {
            return true;
        }
        let b = view.buffer();
        let next = self
            .0
            .memory
            .borrow_mut()
            .navigate(direction, || Draft::read(&b));
        let Some(next) = next else {
            return false;
        };
        self.0.replacing.set(true);
        // Group the replacement for Undo. set_text would erase undo history.
        b.begin_user_action();
        b.delete(&mut b.start_iter(), &mut b.end_iter());
        b.insert(&mut b.start_iter(), &next.text);
        let at = |offset: i32| b.iter_at_offset(offset.clamp(0, b.char_count()));
        b.select_range(&at(next.caret), &at(next.anchor));
        b.end_user_action();
        view.scroll_mark_onscreen(&b.get_insert());
        self.0.replacing.set(false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(text: &str) -> Value {
        json!({"type":"userMessage","content":[{"type":"text","text":text}]})
    }

    #[test]
    fn only_plain_author_text() {
        let text = "Zażółć\n\n  indented";
        let mut item = user(text);
        item["content"] = json!([
            {"type":"text","text":format!("{text}\n\n<codex-file>\nprivate")},
            {"type":"image","url":"data:image/png;base64,private"},
            {"type":"localImage","path":"private"},
            {"type":"text","text":"private","metadata":{"is_visually_hidden_from_conversation":true}},
            {"type":"mention","path":"private"}
        ]);
        assert_eq!(user_text(&item).as_deref(), Some(text));
        item["hidden"] = true.into();
        assert!(user_text(&item).is_none());
        for kind in [
            "agentMessage",
            "hookPrompt",
            "reasoning",
            "toolAnswer",
            "commandExecution",
        ] {
            let mut item = user("private");
            item["type"] = kind.into();
            assert!(user_text(&item).is_none());
        }
        for auto in [
            "\n\n<codex-file>\nprivate",
            "I approved a single retry of the deferred request",
            "This chat has reached its configured usage limit.",
            "The previous request is still awaiting a decision. Skip it for now.",
            "<environment_context>private",
        ] {
            assert!(user_text(&user(auto)).is_none());
        }
    }

    #[test]
    fn edits_only_reuse_visible_prompt_text() {
        let msg = "  Keep spacing\n  and Unicode żółw  ";
        let mut item = user(&format!("{msg}\n\n<codex-file>\nprivate"));
        assert_eq!(edit_text(&item).as_deref(), Some(msg));
        item["type"] = "steeringUserMessage".into();
        assert!(edit_text(&item).is_none());
        assert!(!editable("PLEASE IMPLEMENT THIS PLAN:\nproposal"));
        assert!(!editable("  <send_user_message_question_reply>answer"));
        assert!(!editable("  # Files mentioned by the user:\nfile"));
        assert!(!editable("bad\0draft"));
        assert!(!editable(&"x".repeat(SINGLE + 1)));
    }

    #[test]
    fn hidden_byte_ranges_never_enter_recall() {
        let mut item = user("żółwprivate");
        for (start, visible) in [(7, Some("żółw")), (1, None), (100, None), (0, None)] {
            item["content"][0]["text_elements"] =
                json!([{"byteRange":{"start":start,"end":14},"placeholder":"private"}]);
            assert_eq!(user_text(&item).as_deref(), visible);
        }
    }

    #[test]
    fn older_pages_and_steering_stay_in_order() {
        let mut log = Log::default();
        let mut steer = user("later");
        steer["type"] = "steeringUserMessage".into();
        log.push("other chat", false);
        log.page(
            &[
                json!({"items":[user("second"),steer]}),
                json!({"items":[user("first")]}),
            ],
            false,
        );
        log.page(&[json!({"items":[user("oldest")]})], true);
        log.push("now", false);
        log.push("now", false);
        let history: Vec<_> = log.entries.iter().map(Rc::as_ref).collect();
        assert_eq!(history, ["now", "later", "second", "first", "oldest"]);
    }

    #[test]
    fn exact_draft_survives_history_refresh() {
        let mut m = Memory::default();
        m.log.push("one", false);
        m.log.push("two\n🌱", false);
        let start = || Draft {
            text: "  text\n🌱\n".into(),
            caret: 2,
            anchor: 8,
        };
        let unused = || panic!("must not read the edited buffer again");
        assert!(m.navigate(Move::Newer, unused).is_none());
        assert_eq!(m.navigate(Move::Older, start).unwrap().caret, 5);
        m.log.push("newly arrived", false);
        assert_eq!(m.navigate(Move::Older, unused).unwrap().text, "one");
        assert_eq!(m.navigate(Move::Newer, unused).unwrap().text, "two\n🌱");
        let draft = m.navigate(Move::Newer, unused).unwrap();
        assert_eq!(
            (draft.text, draft.caret, draft.anchor),
            (start().text, 2, 8)
        );
        assert_eq!(
            m.navigate(Move::Older, start).unwrap().text,
            "newly arrived"
        );
        assert_eq!(
            m.navigate(Move::Restore, unused).unwrap().text,
            start().text
        );
    }

    #[test]
    fn bounded_and_recent_first() {
        let mut log = Log::default();
        for n in 0..COUNT + 50 {
            log.push(&n.to_string(), false);
        }
        assert_eq!(log.entries.len(), COUNT);
        assert_eq!(log.entries.back().unwrap().as_ref(), "50");
        for n in 0..12 {
            log.push(&format!("{n:02}{}", "x".repeat(SINGLE - 2)), false);
        }
        log.push(&"x".repeat(SINGLE + 1), false);
        log.push(" ", false);
        assert_eq!(log.bytes, BYTES);
        assert_eq!(log.entries.len(), BYTES / SINGLE);
    }
}
