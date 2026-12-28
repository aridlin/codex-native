//! Window-local back and forward lists. Retain identifiers and a reading
//! position only. Drafts and active tasks still use the ordinary page switch.
mod bookmark;
mod replies;
use super::{Client, Hidden, Request, inbox};
use crate::{
    Phase,
    transcript::{self, title},
};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::rc::Rc;

const LIMIT: usize = 64;
const LOAD_OLDER: u8 = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Chat {
    pub web: bool,
    pub id: Option<String>,
}
#[derive(Clone, Debug)]
pub(super) struct Visit {
    chat: Chat,
    position: Option<Position>,
}
#[derive(Clone, Debug)]
struct Position {
    key: String,
    offset: f64,
    height: f64,
}

impl Position {
    // Keep GTK's fractional scroll value intact. Rounding it before GTK
    // paints the viewport moves the text by a pixel after Back or Forward.
    fn top(&self, y: f64, height: f64) -> f64 {
        y + if self.offset > 0. && self.height != height {
            self.offset * height / self.height
        } else {
            self.offset
        }
    }
}
#[derive(Default)]
pub(super) struct Visits {
    bookmark: bookmark::Bookmark,
    saved: Option<Visit>,
    back: Vec<Visit>,
    forward: Vec<Visit>,
    returning: Option<(Position, u8)>,
    reply: Option<(String, u8)>,
    scroll: Option<Rc<()>>,
}
pub struct Lookup {
    from: Chat,
    id: String,
    back: bool,
    login: u64,
    epoch: u64,
}
fn push(list: &mut Vec<Visit>, entry: Visit) {
    if list.last().is_some_and(|v| v.chat == entry.chat) {
        list.pop();
    }
    if list.len() >= LIMIT {
        list.remove(0);
    }
    list.push(entry);
}
impl Visits {
    fn side(&self, back: bool) -> &[Visit] {
        if back { &self.back } else { &self.forward }
    }
    fn side_mut(&mut self, back: bool) -> &mut Vec<Visit> {
        if back {
            &mut self.back
        } else {
            &mut self.forward
        }
    }
    fn next(&self, back: bool, current: &Chat) -> Option<&Visit> {
        self.side(back)
            .iter()
            .rev()
            .chain(self.saved.iter().filter(|_| back))
            .find(|e| e.chat != *current)
    }
    fn pop(&mut self, back: bool, current: &Chat) -> Option<Visit> {
        let list = self.side_mut(back);
        while let Some(v) = list.pop() {
            if &v.chat != current {
                return Some(v);
            }
        }
        if back {
            self.saved.take().filter(|v| v.chat != *current)
        } else {
            None
        }
    }
    pub(super) fn commit(&mut self, from: Visit, direction: Option<bool>, restore: bool) {
        self.returning = None;
        self.reply = None;
        self.scroll = None;
        if let Some(back) = direction {
            if let Some(target) = self.pop(back, &from.chat) {
                if restore {
                    self.returning = target.position.map(|p| (p, LOAD_OLDER));
                }
                push(self.side_mut(!back), from);
            }
        } else {
            self.forward.clear();
            push(&mut self.back, from);
        }
    }
    fn archived(&mut self, id: &str) {
        let keep = |v: &Visit| v.chat.web || v.chat.id.as_deref() != Some(id);
        self.back.retain(keep);
        self.forward.retain(keep);
    }
}
impl Client {
    fn current_chat(&self) -> Chat {
        Chat {
            web: self.web.active,
            id: self.current_id().map(str::to_owned),
        }
    }
    pub(super) fn departure(&self) -> Visit {
        Visit {
            chat: self.current_chat(),
            position: self.reading_position(),
        }
    }
    pub fn sync_visits(&self) {
        let now = self.current_chat();
        let enabled = self.can_navigate();
        let present = |back| self.tasks.visits.next(back, &now).is_some();
        let back = present(true);
        let forward = present(false);
        self.sync_bookmark();
        self.ui.last_chat.set_visible(
            now.id.is_none()
                && !now.web
                && self
                    .tasks
                    .visits
                    .next(true, &now)
                    .is_some_and(|v| !v.chat.web && v.chat.id.is_some()),
        );
        self.ui.last_chat.set_sensitive(enabled && self.ready);
        self.ui.travel.set_visible(back || forward);
        self.ui.back.set_sensitive(enabled && back);
        self.ui.forward.set_sensitive(enabled && forward);
    }
    pub fn forget_visit(&mut self, id: &str) {
        self.tasks.visits.archived(id);
        self.remove_closed_chat(false, id);
        self.forget_bookmark(id);
        self.sync_visits();
    }
    pub fn travel(&mut self, back: bool) {
        if !self.foreground || !self.can_navigate() {
            return;
        }
        let from = self.current_chat();
        let Some(next) = self.tasks.visits.next(back, &from) else {
            self.ui.message(
                if back {
                    "No earlier chat in this window."
                } else {
                    "No later chat in this window."
                },
                false,
            );
            return;
        };
        let Chat { web, id } = next.chat.clone();
        let Some(id) = id else {
            return self.change_page(None, web, Some(back), None);
        };
        let row = if web {
            self.inbox
                .site
                .iter()
                .chain(self.inbox.imported.get(&id))
                .chain(&self.inbox.catalog)
                .chain(self.inbox.live.get(&id))
                .filter(|r| r["id"] == id)
                .max_by_key(|r| inbox::when(r))
                .map(|r| json!({"product":"chatgpt","name":title(r),"id":id}))
        } else {
            self.tasks
                .find(&id)
                .map(Hidden::row)
                .or_else(|| self.drafts.empty_rows().into_iter().find(|r| r["id"] == id))
                .or_else(|| {
                    self.chats
                        .iter()
                        .find(|r| !self.inbox.archived && !inbox::web(r) && r["id"] == id)
                        .cloned()
                })
        };
        if let Some(row) = row {
            return self.change_page(Some(row), web, Some(back), None);
        }
        if web || !inbox::valid_id(&id) {
            self.tasks.visits.pop(back, &from);
            self.sync_visits();
            self.ui
                .message("This conversation is no longer available.", false);
            return;
        }
        if !self.ready {
            self.ui
                .message("Reconnect to open a saved conversation.", false);
            return;
        }
        // An older visit may be off the current page or outside the active
        // section. Resolve it by exact ID without disturbing sidebar filters.
        self.tasks.navigation += 1;
        let params = json!({"limit":1,"archived":false,"currentAccountOnly":true,"modelProviders":[],"includedThreadIds":[id]});
        self.request(
            Request::Visit(Lookup {
                from,
                id,
                back,
                login: self.login,
                epoch: self.tasks.navigation,
            }),
            "thread/list",
            params,
        );
    }
    pub fn visit_reply(&mut self, lookup: &Lookup, v: &Value) {
        if self.login != lookup.login
            || self.tasks.navigation != lookup.epoch
            || self.current_chat() != lookup.from
            || !self.can_navigate()
            || self
                .tasks
                .visits
                .next(lookup.back, &lookup.from)
                .is_none_or(|t| t.chat.web || t.chat.id.as_ref() != Some(&lookup.id))
        {
            return;
        }
        let r = &v["result"];
        let Some(rows) = r["data"].as_array().filter(|_| v["error"].is_null()) else {
            self.ui
                .message("Could not look up that conversation. Try again.", true);
            return;
        };
        let Some(row) = rows
            .iter()
            .find(|row| !inbox::web(row) && row["archived"] != true && row["id"] == lookup.id)
        else {
            self.forget_visit(&lookup.id);
            self.ui
                .message("That conversation is no longer in Recent.", false);
            return;
        };
        self.active
            .receipts
            .update(&lookup.id, &r["readStates"][&lookup.id]);
        self.change_page(Some(row.clone()), false, Some(lookup.back), None);
    }
    fn reading_position(&self) -> Option<Position> {
        if self.web.active
            || self.active.id.is_none()
            || !self.ui.history.is_mapped()
            || self.ui.follow.following()
        {
            return None;
        }
        let scroll = self.ui.history.vadjustment();
        let document = self.ui.transcript.parent()?;
        let mut row = self.ui.transcript.first_child();
        while let Some(w) = row {
            row = w.next_sibling();
            let Some(rect) = w.compute_bounds(&document) else {
                continue;
            };
            let y = f64::from(rect.y()) - scroll.value();
            if y >= scroll.page_size() {
                break;
            }
            if w.is_mapped()
                && rect.height() > 0.
                && y + f64::from(rect.height()) > 0.
                && let Some(key) = transcript::row_key(&w)
                && key.len() <= 1024
            {
                return Some(Position {
                    key,
                    offset: -y,
                    height: f64::from(rect.height()),
                });
            }
        }
        None
    }
    pub fn cancel_restore(&mut self) {
        self.tasks.visits.returning = None;
        self.tasks.visits.reply = None;
        self.tasks.visits.scroll = None;
    }
    // Called after the saved turns have been rendered but before sending any
    // read receipt. A return to an earlier message must keep new work unread.
    pub fn restore_visit(&mut self) -> bool {
        if !self.foreground || self.active.phase != Phase::Idle {
            return false;
        }
        if self.restore_reply() {
            return true;
        }
        let Some((pos, left)) = self.tasks.visits.returning.take() else {
            return false;
        };
        let mut row = self.ui.transcript.first_child();
        while let Some(w) = row {
            row = w.next_sibling();
            if transcript::row_key(&w).as_ref() != Some(&pos.key) {
                continue;
            }
            let Some(doc) = self.ui.transcript.parent() else {
                break;
            };
            let (w, doc) = (w.downgrade(), doc.downgrade());
            self.ui.follow.seek();
            let ticket = Rc::downgrade(self.tasks.visits.scroll.insert(Rc::new(())));
            let first = std::cell::Cell::new(true);
            self.ui.history.add_tick_callback(move |history, _| {
                if ticket.upgrade().is_none() {
                    return glib::ControlFlow::Break;
                }
                if first.replace(false) {
                    return glib::ControlFlow::Continue;
                }
                if let (Some(row), Some(doc)) = (w.upgrade(), doc.upgrade())
                    && row.is_mapped()
                    && let Some(rect) = row.compute_bounds(&doc)
                {
                    let top = pos.top(f64::from(rect.y()), f64::from(rect.height()));
                    history.vadjustment().set_value(top);
                }
                glib::ControlFlow::Break
            });
            return true;
        }
        if left > 0 && !self.active.older.is_null() && !self.active.goal.running() {
            self.tasks.visits.returning = Some((pos, left - 1));
            self.history(true);
            return true;
        }
        self.ui.bottom();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_scroll_survives_navigation_and_reflow() {
        let mut pos = Position {
            key: "row".into(),
            offset: 75.75,
            height: 150.,
        };
        assert_eq!(pos.top(600., 150.), 675.75);
        assert_eq!(pos.top(600., 300.), 751.5);
        pos.offset = -7.25;
        assert_eq!(pos.top(600., 300.), 592.75);
    }

    fn visit(id: &str, web: bool) -> Visit {
        Visit {
            chat: Chat {
                web,
                id: (!id.is_empty()).then(|| id.into()),
            },
            position: None,
        }
    }
    #[test]
    fn back_forward_branch_and_first_page() {
        let mut h = Visits::default();
        let new = visit("", false);
        let a = visit("a", false);
        let b = visit("b", false);
        h.commit(new.clone(), None, false);
        h.commit(a.clone(), None, false);
        assert_eq!(h.next(true, &b.chat).unwrap().chat, a.chat);
        h.commit(b.clone(), Some(true), true);
        assert_eq!(h.next(true, &a.chat).unwrap().chat, new.chat);
        assert_eq!(h.next(false, &a.chat).unwrap().chat, b.chat);
        h.commit(a.clone(), Some(false), true);
        h.commit(b, Some(true), true);
        h.commit(a, None, false);
        assert!(h.forward.is_empty());
    }
    #[test]
    fn restart_is_one_step_back_and_never_forward() {
        let fresh = visit("", false);
        let previous = visit("last", false);
        let mut h = Visits {
            saved: Some(previous.clone()),
            ..Default::default()
        };
        assert!(h.next(false, &fresh.chat).is_none());
        assert_eq!(h.next(true, &fresh.chat).unwrap().chat, previous.chat);
        h.commit(fresh.clone(), Some(true), true);
        assert!(h.saved.is_none());
        assert!(h.next(true, &previous.chat).is_none());
        assert_eq!(h.next(false, &previous.chat).unwrap().chat, fresh.chat);
        h.commit(previous.clone(), Some(false), true);
        assert_eq!(h.next(true, &fresh.chat).unwrap().chat, previous.chat);
    }

    #[test]
    fn archive_only_removes_the_matching_product() {
        let mut h = Visits::default();
        let native = visit("same", false);
        let web = visit("same", true);
        h.back = vec![native.clone(), web.clone(), native.clone()];
        h.forward = vec![native];
        h.archived("same");
        assert_eq!(h.back.len(), 1);
        assert_eq!(h.back[0].chat, web.chat);
        assert!(h.forward.is_empty());
    }
    #[test]
    fn history_has_a_bound_and_keeps_adjacent_entries_distinct() {
        let mut h = Visits::default();
        for n in 0..LIMIT + 6 {
            h.commit(visit(&n.to_string(), false), None, false);
        }
        h.commit(visit(&(LIMIT + 5).to_string(), false), None, false);
        assert_eq!(h.back.len(), LIMIT);
        assert_eq!(h.back[0].chat.id.as_deref(), Some("6"));
        let last = h.back.last().unwrap().chat.clone();
        let next = h.next(true, &last).unwrap().chat.clone();
        assert_ne!(last, next);
        assert_eq!(h.pop(true, &last).unwrap().chat, next);
    }
}
