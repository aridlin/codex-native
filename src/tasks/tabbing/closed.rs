//! The tab switcher holds identifiers and an insertion point. Parked drafts
//! keep their original owner until the tab or a draft is explicitly reopened.
use super::{Client, Item, inbox, item};
use crate::{
    Request,
    tabs::{
        self,
        picker::{self, Place},
    },
    transcript::title,
};
use gtk::prelude::*;
use serde_json::{Value, json};

const MAX_CLOSED: usize = 32;
#[derive(Clone, Debug)]
pub(in crate::tasks) struct Closed {
    pub(in crate::tasks) page: u64,
    id: Option<String>,
    web: bool,
    title: String,
    next: Option<u64>,
    index: usize,
}
impl Closed {
    pub(super) fn new(
        page: u64,
        id: Option<String>,
        web: bool,
        title: String,
        order: &[u64],
    ) -> Self {
        let index = order.iter().position(|&k| k == page).unwrap_or(order.len());
        Self {
            page,
            id,
            web,
            title,
            next: order.get(index + 1).copied(),
            index,
        }
    }
    fn before(&self, order: &[u64]) -> Option<u64> {
        self.next
            .filter(|k| order.contains(k))
            .or_else(|| order.get(self.index).copied())
    }
    fn same(&self, other: &Self) -> bool {
        self.page == other.page
            || (self.id.is_some() && self.web == other.web && self.id == other.id)
    }
}
fn remember(list: &mut Vec<Closed>, tab: Closed) {
    list.retain(|e| !e.same(&tab));
    if list.len() >= MAX_CLOSED {
        list.remove(0);
    }
    list.push(tab);
}
impl Client {
    pub(super) fn remember_closed(&mut self, tab: Closed) {
        remember(&mut self.tasks.closed, tab);
    }
    pub(crate) fn remove_closed_chat(&mut self, web: bool, id: &str) {
        self.tasks
            .closed
            .retain(|tab| tab.web != web || tab.id.as_deref() != Some(id));
    }
    pub(crate) fn consume_closed_blank(&mut self, key: u64) -> bool {
        let Some(index) = self
            .tasks
            .closed
            .iter()
            .position(|e| e.page == key && e.id.is_none())
        else {
            return false;
        };
        self.tasks.closed.remove(index);
        true
    }
    fn web_tab_row(&self, id: &str) -> Option<&Value> {
        self.inbox
            .site
            .iter()
            .chain(self.inbox.imported.get(id))
            .chain(&self.inbox.catalog)
            .chain(self.inbox.live.get(id))
            .filter(|r| r["id"] == id)
            .max_by_key(|r| inbox::when(r))
    }
    fn listed_closed(&self, tab: &Closed) -> Item {
        let (name, draft) = match tab.id.as_deref() {
            Some(id) => {
                let text = if tab.web {
                    self.web_tab_row(id)
                        .map(title)
                        .unwrap_or_else(|| "ChatGPT chat".into())
                } else {
                    tab.title.clone()
                };
                (text, self.drafts.has(tab.web, Some(id)))
            }
            None => {
                let text = self.drafts.blank_title(tab.page, tab.web);
                let present = text.is_some();
                (text.unwrap_or_else(|| "New chat".into()), present)
            }
        };
        Item {
            key: tab.page,
            web: tab.web,
            title: name,
            status: if draft { "DRAFT" } else { "" },
            unread: false,
        }
    }
    pub(super) fn open_tab_picker(&self) {
        let key = self.active.tx.page;
        let mut rows = Vec::new();
        for (index, id) in self.tasks.order.iter().enumerate() {
            let row = if *id == key {
                item(&self.active, &self.ui.page, &self.web)
            } else if let Some(h) = self.tasks.pages.get(id) {
                item(&h.task, &h.page, &h.web)
            } else {
                continue;
            };
            rows.push((Place::Main(index + 1), row));
        }
        for h in self.tasks.pages.values().filter(|h| h.host.is_some()) {
            rows.push((Place::Window, item(&h.task, &h.page, &h.web)));
        }
        for closed in self.tasks.closed.iter().rev() {
            rows.push((Place::Closed, self.listed_closed(closed)));
        }
        picker::show(&self.ui.window, &self.active.tx, key, rows);
    }
    pub(super) fn reopen_tab(&mut self, key: Option<u64>) {
        if !self.ready_for_tab() {
            return;
        }
        let Some(tab) = self
            .tasks
            .closed
            .iter()
            .rev()
            .find(|t| key.is_none_or(|k| k == t.page))
            .cloned()
        else {
            self.ui.message("No recently closed tab to reopen.", false);
            return;
        };
        let Some(id) = tab.id.as_deref() else {
            self.restore_closed(tab, None);
            return;
        };
        if self.web.active == tab.web && self.current_id() == Some(id) {
            self.tasks.closed.retain(|t| t.page != tab.page);
            self.ui.prompt.grab_focus();
            return;
        }
        // A running task stays live even after the tab was closed. Always
        // reattach to that exact page before considering a history load.
        if let Some(key) = self.tasks.by_chat(tab.web, id) {
            if !self.tabs_contain(key) {
                let before = tab.before(&self.tasks.order);
                tabs::insert(&mut self.tasks.order, key, before);
            }
            self.select_tab(key);
            self.tasks.closed.retain(|t| t.page != tab.page);
            return;
        }
        let row = if tab.web {
            self.web_tab_row(id)
                .map(|row| json!({"id":id,"product":"chatgpt","name":title(row)}))
        } else {
            self.drafts
                .empty_rows()
                .into_iter()
                .find(|r| r["id"] == id)
                .or_else(|| {
                    self.inbox
                        .codex_rows()
                        .find(|r| !self.inbox.archived && r["id"] == id)
                        .cloned()
                })
        };
        if !tab.web && !self.ready {
            self.ui.message("Reconnect to reopen this tab.", false);
            return;
        }
        if let Some(row) = row {
            self.restore_closed(tab, Some(row));
        } else if !tab.web && inbox::valid_id(id) {
            self.tasks.navigation += 1;
            self.request(Request::ReopenTab(self.login,self.tasks.navigation,tab.page),"thread/list",
                json!({"limit":1,"archived":false,"currentAccountOnly":true,"modelProviders":[],"includedThreadIds":[id]}));
        } else if tab.web && self.drafts.has(true, Some(id)) {
            // The browser may have been disconnected on close. A local
            // editor still owns this draft, even if its title was cleared.
            let row = json!({"id":id,"product":"chatgpt","name":"ChatGPT chat"});
            self.restore_closed(tab, Some(row));
        } else {
            self.tasks.closed.retain(|t| t.page != tab.page);
            self.ui.message("This chat is no longer available.", false);
        }
    }
    pub fn reopen_reply(&mut self, login: u64, epoch: u64, key: u64, v: &Value) {
        if self.login != login || self.tasks.navigation != epoch || !self.can_switch_tab() {
            return;
        }
        let Some(tab) = self
            .tasks
            .closed
            .iter()
            .find(|e| e.page == key && !e.web)
            .cloned()
        else {
            return;
        };
        let Some(id) = tab.id.as_deref() else {
            return;
        };
        let r = &v["result"];
        let Some(rows) = r["data"].as_array().filter(|_| v["error"].is_null()) else {
            self.ui
                .message("Could not check the closed tab. Try again.", true);
            return;
        };
        let Some(row) = rows
            .iter()
            .find(|r| r["id"] == id && !inbox::web(r) && r["archived"] != true)
        else {
            self.remove_closed_chat(false, id);
            self.ui
                .message("That conversation is no longer in Recent.", false);
            return;
        };
        self.active.receipts.update(id, &r["readStates"][id]);
        self.restore_closed(tab, Some(row.clone()));
    }
    fn restore_closed(&mut self, tab: Closed, row: Option<Value>) {
        let previous = self.active.tx.page;
        self.add_tab(row);
        let fresh = self.active.tx.page;
        if previous == fresh {
            return;
        }
        if tab.id.is_none() {
            self.set_product(tab.web);
            self.drafts.move_blank_pair(tab.page, fresh);
            self.drafts.clone().restore(self);
        }
        self.tasks.closed.retain(|t| t.page != tab.page);
        self.tasks.order.retain(|&p| p != fresh);
        let before = tab.before(&self.tasks.order);
        tabs::insert(&mut self.tasks.order, fresh, before);
        self.sync();
        self.refresh_badges();
        self.ui.prompt.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn closed(page: u64, id: Option<&str>, web: bool) -> Closed {
        Closed::new(
            page,
            id.map(str::to_owned),
            web,
            String::new(),
            &[1, page, 3],
        )
    }
    #[test]
    fn restoration_tracks_neighbor_then_falls_back_to_position() {
        let tab = closed(2, None, false);
        assert_eq!(tab.before(&[1, 8, 3]), Some(3));
        assert_eq!(tab.before(&[1, 5]), Some(5));
        assert_eq!(tab.before(&[1]), None);
    }
    #[test]
    fn blanks_and_products_remain_distinct_and_list_is_bounded() {
        let mut list = vec![];
        for (key, id, web) in [
            (7, None, false),
            (8, None, false),
            (9, Some("a"), false),
            (10, Some("a"), true),
            (11, Some("a"), false),
        ] {
            remember(&mut list, closed(key, id, web));
        }
        assert_eq!(
            list.iter().map(|t| t.page).collect::<Vec<_>>(),
            [7, 8, 10, 11]
        );
        for id in 20..(20 + MAX_CLOSED as u64) {
            remember(&mut list, closed(id, None, false));
        }
        assert_eq!(list.len(), MAX_CLOSED);
        assert_eq!(list[0].page, 20);
    }
}
