//! Search only the message arrays already in this session. Keep offsets into
//! those arrays, not a second copy of an export or a persistent search index.
use super::{
    Event, H, Rc, SIZE, Saved, Search, State, clean, emit, glib, inbox, listed,
    occurrences::{Preview, excerpt},
    string, title, ui,
};
use gtk::prelude::*;
use inbox::Inbox;
use std::time::{Duration, Instant};

pub(super) const HINT: &str = "Search imported chats and messages already loaded in this session. Title-only chats are excluded.";

pub(super) struct Selection {
    pub scope: (u64, u64),
    pub id: String,
    pub index: usize,
    pub query: String,
}

struct Match {
    chat: usize,
    index: usize,
    role: &'static str,
    start: usize,
    end: usize,
}

pub(super) struct Results {
    pattern: glib::Regex,
    ids: Vec<String>,
    chat: usize,
    scanned: usize,
    hits: Vec<Match>,
    pub page: usize,
    pub preview: Option<Saved>,
    excerpts: Vec<Preview>,
}

impl Results {
    fn new(inbox: &Inbox, query: &str) -> Option<Self> {
        let pattern = crate::find::literal(query)?;
        // Exactly the same precedence as Inbox::messages. Neither browser
        // history titles nor Codex threads are part of this source.
        let mut rows: Vec<_> = inbox
            .live
            .iter()
            .chain(
                inbox
                    .imported
                    .iter()
                    .filter(|(id, _)| !inbox.live.contains_key(*id)),
            )
            .filter(|(id, row)| inbox::valid_id(id) && row["id"] == id.as_str())
            .map(|(id, row)| (std::cmp::Reverse(inbox::when(row)), id))
            .collect();
        rows.sort_unstable();
        Some(Self {
            pattern,
            ids: rows.into_iter().map(|(_, id)| id.clone()).collect(),
            chat: 0,
            scanned: 0,
            hits: Vec::new(),
            page: 0,
            preview: None,
            excerpts: Vec::new(),
        })
    }

    fn visible(&self) -> impl Iterator<Item = &Match> {
        self.hits.iter().skip(self.page * SIZE).take(SIZE)
    }

    pub fn has_next(&self) -> bool {
        self.hits.len() > (self.page + 1) * SIZE
    }

    pub fn move_by(&mut self, forward: bool) -> bool {
        if self.preview.is_some() {
            return false;
        }
        if forward && self.has_next() {
            self.page += 1;
        } else if !forward && self.page > 0 {
            self.page -= 1;
        } else {
            return false;
        }
        true
    }

    // Stop at one page plus one lookahead. Return to the GTK event loop on
    // large exports, including sparse and absent queries.
    fn scan(&mut self, inbox: &Inbox, budget: Duration) -> bool {
        let started = Instant::now();
        while self.chat < self.ids.len() && !self.has_next() {
            let messages = inbox.messages(&self.ids[self.chat]);
            if self.scanned >= messages.len() {
                self.chat += 1;
                self.scanned = 0;
            } else {
                self.scanned += 1;
                let index = messages.len() - self.scanned;
                let message = &messages[index];
                let role = match string(&message["role"]) {
                    "user" => Some("YOU"),
                    "assistant" => Some("CHATGPT"),
                    _ => None,
                };
                if let Some(role) = role {
                    let text = glib::GString::from(string(&message["text"]));
                    if let Ok(found) = self
                        .pattern
                        .match_(text.as_gstr(), glib::RegexMatchFlags::empty())
                        && let Some((a, b)) = found.fetch_pos(0)
                    {
                        self.hits.push(Match {
                            chat: self.chat,
                            index,
                            role,
                            start: a as usize,
                            end: b as usize,
                        });
                    }
                }
            }
            if started.elapsed() >= budget {
                return false;
            }
        }
        true
    }
}

fn snippet(p: &Preview) -> (String, (u32, u32)) {
    let a = p.text[..p.span.start]
        .char_indices()
        .rev()
        .nth(40)
        .map_or(0, |(i, _)| i);
    let b = p.text[p.span.end..]
        .char_indices()
        .nth(150)
        .map_or(p.text.len(), |(i, _)| p.span.end + i);
    let prefix = if a > 0 { "…" } else { "" };
    let suffix = if b < p.text.len() { "…" } else { "" };
    let snippet = format!(
        "{prefix}{}{suffix}",
        p.text[a..b].replace(['\n', '\r', '\t'], " ")
    );
    let start = prefix.len() + p.span.start - a;
    (snippet, (start as u32, (start + p.span.len()) as u32))
}

impl State {
    pub(super) fn is_local(&self) -> bool {
        self.source.selected() == 1
    }

    pub(super) fn scan_local(self: &Rc<Self>, inbox: &Inbox) {
        let mut local = self.local.borrow_mut();
        if local.is_none() {
            *local = Results::new(inbox, self.field.text().trim());
        }
        let Some(results) = local.as_mut() else {
            drop(local);
            return self.sync("Try another phrase.");
        };
        if !results.scan(inbox, Duration::from_millis(4)) {
            self.queued.set(true);
            let tx = self.tx.clone();
            glib::timeout_add_local_once(Duration::from_millis(1), move || {
                emit(&tx, Event::HistorySearch)
            });
            return;
        }
        let mut excerpts = Vec::new();
        for hit in results.visible() {
            let id = &results.ids[hit.chat];
            let message = &inbox.messages(id)[hit.index];
            let text = string(&message["text"]);
            let chat = inbox.live.get(id).unwrap_or_else(|| &inbox.imported[id]);
            let p = excerpt(hit.role, text, hit.start, hit.end);
            let (snippet, span) = snippet(&p);
            let line = gtk::Box::new(H, 8);
            let heading = ui::short(&clean(&title(chat)));
            heading.add_css_class("history-title");
            line.append(&ui::product_icon(true));
            line.append(&heading);
            line.append(&ui::label(hit.role, "minor"));
            self.list
                .append(&listed(self, &line, &snippet, Some(span), "Preview ›"));
            excerpts.push(p);
        }
        results.excerpts = excerpts;
        let page = results.page + 1;
        let empty = results.ids.is_empty();
        drop(local);
        if let Some(row) = self.list.row_at_index(0) {
            self.list.select_row(Some(&row));
            self.sync(&format!(
                "Page {page}  ·  Enter opens chat  ·  Alt Enter previews"
            ));
        } else if empty {
            self.sync("No ChatGPT messages here yet. Import an export or load a chat first.");
        } else {
            self.sync("No matches in imported or loaded ChatGPT messages.");
        }
    }

    pub(super) fn inspect_local(&self, row: &gtk::ListBoxRow) {
        let mut local = self.local.borrow_mut();
        let Some(results) = local.as_mut() else {
            return;
        };
        let Some(message) = results
            .excerpts
            .get(row.index() as usize)
            .filter(|_| results.preview.is_none())
            .cloned()
        else {
            return;
        };
        results.preview = Some(self.save(row));
        drop(local);
        self.preview(&message);
        self.field.grab_focus_without_selecting();
    }

    pub(super) fn select_local(&self, row: &gtk::ListBoxRow) {
        let local = self.local.borrow();
        let Some(results) = local.as_ref() else {
            return;
        };
        let index = results
            .preview
            .as_ref()
            .map_or(row.index(), |saved| saved.selection);
        let Some(hit) = results.visible().nth(index as usize) else {
            return;
        };
        let Some(scope) = self.scope.get() else {
            return;
        };
        let selected = Selection {
            scope,
            id: results.ids[hit.chat].clone(),
            index: hit.index,
            query: self.field.text().trim().to_owned(),
        };
        drop(local);
        self.close();
        // Keep local terms out of HistoryHit and out of deferred Codex
        // navigation even if a refresh or account change races this event.
        self.local_hit.replace(Some(selected));
        emit(&self.tx, Event::HistorySearch);
    }
}

impl Search {
    pub fn local_changed(&self) {
        let state = &self.state;
        state.local_hit.take();
        if state.is_local() && state.dialog.is_visible() && state.local.borrow().is_some() {
            state.invalidate();
            state.sync("Local messages changed. Press Enter to search again.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_loaded_text_and_live_wins_over_import() {
        let mut inbox = Inbox::default();
        let row = |id: &str, text: &str| json!({"id":id,"name":"needle","messages":[{"role":"assistant","text":text}]});
        inbox.live.insert("one".into(), row("one", "new text"));
        inbox
            .imported
            .insert("one".into(), row("one", "old needle"));
        inbox
            .imported
            .insert("invalid/id".into(), row("invalid/id", "needle"));
        inbox.catalog.push(row("catalog", "needle"));
        inbox.site.push(row("browser", "needle"));
        inbox.codex.push(row("codex", "needle"));
        inbox.live.insert(
            "two".into(),
            json!({"id":"two","messages":[{"role":"tool","text":"needle"}]}),
        );
        let mut search = Results::new(&inbox, "needle").unwrap();
        assert!(search.scan(&inbox, Duration::MAX));
        assert!(search.hits.is_empty());
        inbox.live.clear();
        let mut search = Results::new(&inbox, "needle").unwrap();
        assert!(search.scan(&inbox, Duration::MAX));
        assert_eq!(search.hits.len(), 1);
        assert_eq!(search.ids[search.hits[0].chat], "one");
    }

    #[test]
    fn sparse_paging_is_lazy_repeatable_and_keeps_message_indexes() {
        let mut inbox = Inbox::default();
        let mut messages = Vec::new();
        for _ in 0..SIZE * 2 + 1 {
            messages.push(json!({"role":"user","text":"not found"}));
            messages.push(json!({"role":"assistant","text":"match match"}));
        }
        let count = messages.len();
        inbox
            .imported
            .insert("chat".into(), json!({"id":"chat","messages":messages}));
        let mut search = Results::new(&inbox, "match").unwrap();
        assert!(!search.scan(&inbox, Duration::ZERO));
        assert!(search.scan(&inbox, Duration::MAX));
        assert_eq!(search.hits.len(), SIZE + 1);
        assert_eq!(search.visible().next().unwrap().index, count - 1);
        for page in [1, 2] {
            assert!(search.move_by(true));
            assert!(search.scan(&inbox, Duration::MAX));
            assert_eq!(
                search.visible().next().unwrap().index,
                count - page * SIZE * 2 - 1
            );
        }
        assert!(!search.move_by(true));
        assert!(search.move_by(false));
        assert_eq!(search.visible().count(), SIZE);
        assert!(search.move_by(false));
        assert!(!search.move_by(false));
        assert_eq!(search.visible().next().unwrap().index, count - 1);
    }

    #[test]
    fn unicode_literal_snippets_are_byte_aligned_far_into_long_messages() {
        let mut inbox = Inbox::default();
        let text = format!("{}\nŁÓDŹ.* 📚\n{}", "☃".repeat(9000), "𐐷".repeat(3000));
        inbox.imported.insert(
            "archive".into(),
            json!({"id":"archive","messages":[{"role":"user","text":text}]}),
        );
        let mut search = Results::new(&inbox, "łódź.*").unwrap();
        assert!(search.scan(&inbox, Duration::MAX));
        let hit = &search.hits[0];
        let p = excerpt(hit.role, &text, hit.start, hit.end);
        let (short, (a, b)) = snippet(&p);
        assert_eq!(&short[a as usize..b as usize], "ŁÓDŹ.*");
        assert_eq!(&p.text[p.span], "ŁÓDŹ.*");
        assert_eq!(hit.role, "YOU");
    }
}
