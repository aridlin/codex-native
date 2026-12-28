//! Resolve bookmarks using the normal account-scoped thread list. The lookup
//! never resumes a session and may not override a later navigation.
use super::{Client, Hidden, Phase, Rc, Request, Value, inbox, json, transcript};
use crate::bookmarks::Key;
use gtk::{glib, prelude::*};

impl Client {
    pub fn open_bookmark(&mut self, login: u64, key: Key) {
        if login != self.login || !key.valid() || !self.foreground {
            return;
        }
        if !self.can_navigate() {
            return self.ui.message(
                "Wait for this chat to finish loading, then try again.",
                false,
            );
        }
        let visible = !self.web.active && self.active.id.as_ref() == Some(&key.thread);
        if visible {
            self.tasks.navigation += 1;
            self.start_bookmark(key.message);
        } else if let Some(row) = self.tasks.find(&key.thread).map(Hidden::row) {
            self.change_page(Some(row), false, None, Some(key.message));
        } else if self.ready {
            self.tasks.navigation += 1;
            let params = json!({"limit":1,"archived":false,"currentAccountOnly":true,"modelProviders":[],"includedThreadIds":[key.thread]});
            self.request(
                Request::OpenBookmark(login, self.tasks.navigation, key),
                "thread/list",
                params,
            );
        } else {
            self.ui
                .message("Reconnect to open a saved conversation.", false)
        }
    }

    pub fn bookmark_reply(&mut self, login: u64, epoch: u64, key: &Key, v: &Value) {
        if self.login != login || self.tasks.navigation != epoch || !self.can_navigate() {
            return;
        }
        let result = &v["result"];
        if !v["error"].is_null() || !result["data"].is_array() {
            return self
                .ui
                .message("Could not look up the bookmarked chat. Try again.", true);
        }
        let Some(row) = transcript::items(&result["data"])
            .iter()
            .find(|r| !inbox::web(r) && r["id"] == key.thread && r["archived"] != true)
        else {
            return self.ui.message(
                "Bookmarked chat unavailable. Restore it first if archived.",
                false,
            );
        };
        self.active
            .receipts
            .update(&key.thread, &result["readStates"][&key.thread]);
        self.change_page(Some(row.clone()), false, None, Some(key.message.clone()));
    }

    pub(in crate::tasks) fn start_bookmark(&mut self, key: String) {
        self.cancel_restore();
        self.ui.set_expanded(false);
        self.ui.dismiss_drawer();
        self.ui.preview.widget().set_visible(false);
        self.ui.progress.dismiss();
        self.ui.find.close(false);
        self.ui.follow.seek();
        self.tasks.visits.reply = Some((key, 15));
        self.restore_reply();
    }

    pub(super) fn restore_reply(&mut self) -> bool {
        if self.active.phase == Phase::Loading {
            return true;
        }
        let Some((key, left)) = self.tasks.visits.reply.take() else {
            return false;
        };
        let mut next = self.ui.transcript.first_child();
        while let Some(row) = next {
            next = row.next_sibling();
            if row.widget_name().as_str() != key {
                continue;
            }
            self.ui.follow.seek();
            let ticket = Rc::downgrade(self.tasks.visits.scroll.insert(Rc::new(())));
            let weak = row.downgrade();
            let follow = self.ui.follow.clone();
            let first = std::cell::Cell::new(true);
            self.active.log.mark_reply(&row);
            self.ui.history.add_tick_callback(move |history, _| {
                if ticket.upgrade().is_none() {
                    return glib::ControlFlow::Break;
                }
                if first.replace(false) {
                    return glib::ControlFlow::Continue;
                }
                if let Some(row) = weak.upgrade().filter(|w| w.is_mapped()) {
                    follow.jump(history, &row);
                }
                glib::ControlFlow::Break
            });
            return true;
        }
        if left > 0
            && self.ready
            && self.active.phase == Phase::Idle
            && !self.active.older.is_null()
            && !self.active.goal.running()
        {
            self.ui.follow.seek();
            self.tasks.visits.reply = Some((key, left - 1));
            self.history(true);
        } else {
            self.ui.message(
                if !self.active.older.is_null() {
                    "Reply not loaded. Load earlier messages and try again."
                } else {
                    "Bookmarked reply unavailable. The bookmark was kept."
                },
                true,
            );
        }
        true
    }
}
