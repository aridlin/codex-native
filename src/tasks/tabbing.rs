//! Explicit tabs stay mounted or parked intact. Ordinary Recent navigation
//! still reuses the active slot and keeps running work in the background.
use super::{Client, Conversation, Phase, Tasks};
use crate::{
    Event, chat, emit, inbox,
    tabs::{self, Action, Host, Item},
    ui,
};
use gtk::{gio, prelude::*};
mod closed;
pub(super) use closed::Closed;

impl Tasks {
    pub(super) fn by_chat(&self, web: bool, id: &str) -> Option<u64> {
        if !web {
            return self.by_thread(id);
        }
        self.pages
            .iter()
            .find_map(|(&k, h)| (h.web.active && h.web.id.as_deref() == Some(id)).then_some(k))
    }
}
fn item(c: &Conversation, page: &ui::Page, web: &chat::Web) -> Item {
    let id = if web.active { &web.id } else { &c.id };
    let status = if web.streaming.is_some() {
        "REPLY"
    } else if web.active && (web.busy || web.pending.is_some()) {
        "SYNC"
    } else {
        c.badge(page)
    };
    Item {
        key: c.tx.page,
        title: if id.is_none() && web.streaming.is_none() {
            let buffer = page.prompt.buffer();
            let start = buffer.start_iter();
            let text = buffer.text(
                &start,
                &buffer.iter_at_offset(buffer.char_count().min(64)),
                false,
            );
            text.lines()
                .map(str::trim)
                .find(|s| !s.is_empty())
                .unwrap_or("New chat")
                .to_owned()
        } else {
            page.title.text().to_string()
        },
        web: web.active,
        status,
        unread: id
            .as_ref()
            .is_some_and(|id| c.receipts.unread(web.active, id)),
    }
}
impl Client {
    pub(super) fn sync_tabs(&self) {
        let active = self.active.tx.page;
        let mut detached = false;
        for slot in self.tasks.pages.values() {
            if let Some(host) = &slot.host {
                detached = true;
                host.refresh(item(&slot.task, &slot.page, &slot.web));
            }
        }
        let show = detached || self.tasks.order.len() > 1;
        // The tab strip already lists these chats. Keep the compact task
        // switcher for background work with no matching tab.
        let other = self.tasks.pages.iter().any(|(id, h)| {
            h.task.id.is_some() && (!self.tasks.order.contains(id) && h.host.is_none())
        });
        self.ui.switcher.button.set_visible(other);
        let mut rows = Vec::new();
        if show {
            for &key in &self.tasks.order {
                if active == key {
                    rows.push(item(&self.active, &self.ui.page, &self.web));
                } else if let Some(slot) = self.tasks.pages.get(&key) {
                    rows.push(item(&slot.task, &slot.page, &slot.web));
                }
            }
        }
        self.ui.tabs.sync(rows, active, show);
    }
    pub fn close_tab_windows(&mut self) {
        for slot in self.tasks.pages.values_mut() {
            if let Some(host) = slot.host.take() {
                host.release(&slot.page);
            }
        }
    }
    pub(super) fn tabs_contain(&self, key: u64) -> bool {
        self.tasks.order.contains(&key)
            || self.tasks.pages.get(&key).is_some_and(|s| s.host.is_some())
    }
    pub fn tab_action(&mut self, action: Action) {
        if !self.foreground {
            return;
        }
        let current = self.active.tx.page;
        if self.tasks.order.is_empty() {
            self.tasks.order.push(current);
        }
        match action {
            Action::Move { key, before } => tabs::reorder(&mut self.tasks.order, key, before),
            Action::Overview => self.open_tab_picker(),
            Action::Reopen(key) => self.reopen_tab(key),
            Action::Select(key) => {
                if key == current {
                    self.ui.tabs.reveal(key);
                }
                self.select_tab(key);
            }
            Action::Number(n) => {
                if let Some(key) = tabs::numbered(&self.tasks.order, n) {
                    // Repeating a shortcut should also reveal a manually
                    // scrolled-away tab, even though selection won't change.
                    if key == current {
                        self.ui.tabs.reveal(key);
                    }
                    self.select_tab(key)
                }
            }
            Action::New => self.add_tab(None),
            Action::Open(key) => {
                if !self.inbox.archived
                    && let Some(row) = self
                        .chats
                        .iter()
                        .find(|row| self.row_key(row) == key)
                        .cloned()
                {
                    self.add_tab(Some(row))
                }
            }
            Action::Detach(key) => self.detach_tab(if key == 0 { current } else { key }),
            Action::Dock { key, before } => self.dock_tab(key, before),
            Action::Close(key) => self.close_tab(if key == 0 { current } else { key }, None),
            Action::Discard(key, original) => self.close_tab(key, Some(original)),
        }
        self.sync_tabs();
    }
    fn ready_for_tab(&self) -> bool {
        if !self.can_switch_tab() {
            self.ui.message(
                "Wait for the current request before moving this tab.",
                false,
            );
            return false;
        }
        true
    }
    fn add_tab(&mut self, row: Option<serde_json::Value>) {
        if !self.ready_for_tab() {
            return;
        }
        if let Some(row) = &row
            && let Some(id) = row["id"].as_str()
        {
            let web = inbox::web(row);
            if self.web.active == web && self.current_id() == Some(id) {
                return;
            }
            if let Some(key) = self.tasks.by_chat(web, id) {
                if !self.tabs_contain(key) {
                    self.tasks.order.push(key);
                }
                self.select_tab(key);
                return;
            }
            if !web && !self.ready {
                self.ui.message("Reconnect to open this chat.", false);
                return;
            }
        }
        let next = self.blank_page();
        self.tasks.order.push(next.task.tx.page);
        self.tasks.navigation += 1;
        self.enter_page(next, true);
        self.init_page();
        if let Some(row) = row {
            self.load_row(row);
        } else {
            self.set_product(false);
            self.ui.show_chat(false);
        }
        self.tab_shown();
    }
    pub(super) fn select_tab(&mut self, key: u64) {
        if let Some(host) = self.tasks.pages.get(&key).and_then(|s| s.host.as_ref()) {
            host.window.present();
            return;
        }
        if self.active.tx.page == key {
            self.ui.prompt.grab_focus();
            return;
        }
        if !self.tasks.order.contains(&key) || !self.ready_for_tab() {
            return;
        }
        let Some(target) = self.tasks.pages.remove(&key) else {
            return;
        };
        self.tasks.navigation += 1;
        self.enter_page(target, true);
        self.tab_shown();
    }
    fn tab_shown(&mut self) {
        self.ui.dismiss_drawer();
        self.ui.window.present();
        self.ui.prompt.grab_focus();
        self.render_list();
        self.sync();
        self.viewed();
    }
    fn detach_tab(&mut self, key: u64) {
        if !self.tasks.order.contains(&key) || !self.ready_for_tab() {
            return;
        }
        if key == self.active.tx.page {
            if let Some(next) = self.adjacent(key) {
                self.select_tab(next);
            } else {
                self.add_tab(None);
            }
        }
        if key == self.active.tx.page {
            return;
        }
        let Some(slot) = self.tasks.pages.get_mut(&key) else {
            return;
        };
        if slot.host.is_some() {
            return;
        }
        self.tasks.order.retain(|&id| id != key);
        slot.host = Some(Host::new(&self.ui.window, &slot.page, &slot.task.tx));
        self.with_hidden(key, |c| c.sync());
        self.refresh_badges();
    }
    fn adjacent(&self, key: u64) -> Option<u64> {
        let i = self.tasks.order.iter().position(|&n| n == key)?;
        self.tasks
            .order
            .get(i + 1)
            .or_else(|| self.tasks.order.get(i.checked_sub(1)?))
            .copied()
    }
    fn dock_tab(&mut self, key: u64, before: Option<u64>) {
        let Some(slot) = self.tasks.pages.get_mut(&key) else {
            return;
        };
        let Some(host) = slot.host.take() else { return };
        host.release(&slot.page);
        tabs::insert(&mut self.tasks.order, key, before);
        if self.can_switch_tab() {
            self.select_tab(key);
        }
        self.ui.window.present();
    }
    fn close_tab(&mut self, key: u64, confirmed: Option<String>) {
        if self.tasks.pages.get(&key).is_some_and(|s| s.host.is_some()) {
            self.dock_tab(key, None);
            return;
        }
        if !self.tasks.order.contains(&key) || !self.ready_for_tab() {
            return;
        }
        if self.tasks.order.len() == 1 {
            if let Some((&other, _)) = self.tasks.pages.iter().find(|(_, s)| s.host.is_some()) {
                self.dock_tab(other, None);
            } else {
                let w = self.ui.window.clone();
                gtk::glib::idle_add_local_once(move || w.close());
                return;
            }
        }
        let (c, p, w) = if key == self.active.tx.page {
            (&self.active, &self.ui.page, &self.web)
        } else if let Some(h) = self.tasks.pages.get(&key) {
            (&h.task, &h.page, &h.web)
        } else {
            return;
        };
        if w.holding()
            || w.busy
            || p.attachments.pending()
            || c.phase == Phase::Loading
            || (c.id.is_none() && c.phase != Phase::Idle)
        {
            self.ui
                .message("Wait for this tab to finish loading or sending.", false);
            return;
        }
        let retain = c.retain(p);
        let text = ui::content(&p.prompt);
        let unsaved = crate::drafts::Drafts::editor(c, p);
        let preserve = unsaved && self.recovery.enabled();
        if !retain && ((unsaved && !preserve) || w.started()) && confirmed.as_ref() != Some(&text) {
            let tx = self.active.tx.clone();
            let detail = match (unsaved && !preserve, w.started()) {
                (true, true) => {
                    "The draft will be discarded and the temporary ChatGPT browser will close."
                }
                (false, true) => "The temporary ChatGPT browser will close.",
                _ => {
                    "This tab has an unsent draft. Closing it will discard the draft and any attachments."
                }
            };
            let dialog = gtk::AlertDialog::builder()
                .message("Close this tab?")
                .detail(detail)
                .buttons(["Keep tab", "Close tab"])
                .cancel_button(0)
                .default_button(0)
                .build();
            dialog.choose(
                Some(&self.ui.window),
                gio::Cancellable::NONE,
                move |result| {
                    if matches!(result, Ok(1)) {
                        emit(&tx, Event::Tab(Action::Discard(key, text)));
                    }
                },
            );
            return;
        }
        let web = w.active;
        let id = if web { w.id.clone() } else { c.id.clone() };
        let title = if web || id.is_none() {
            String::new()
        } else {
            p.title.text().chars().take(180).collect()
        };
        let closed = Closed::new(key, id, web, title, &self.tasks.order);
        if key == self.active.tx.page
            && let Some(next) = self.adjacent(key)
        {
            self.select_tab(next);
        }
        if key == self.active.tx.page {
            return;
        }
        if !retain && preserve {
            let mut parked = false;
            self.with_hidden(key, |c| parked = c.drafts.park(c));
            if !parked {
                self.ui
                    .message("Could not keep this draft. The tab is still open.", true);
                return;
            }
        }
        self.remember_closed(closed);
        self.tasks.order.retain(|&id| id != key);
        if retain {
            self.ui.message("Task still open in Recent.", false);
        } else if let Some(mut slot) = self.tasks.pages.remove(&key) {
            slot.task.browser.reset();
            if slot.web.started() {
                slot.web.disconnect();
                self.clear_chat_copies();
            }
            self.retire_requests(key);
            if preserve {
                self.ui
                    .message("Draft kept  ·  Alt Shift T reopens the tab", false);
            }
        }
        self.render_list();
        self.flush_recovery();
    }
}
