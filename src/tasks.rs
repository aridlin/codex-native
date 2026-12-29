//! One app-server connection. Each conversation keeps its widgets, request
//! timers and tool state even when its tab moves between windows.
mod tabbing;
mod visits;
use crate::{
    Client, Conversation, Event, Phase, Request, budget, inbox,
    transcript::{string, title},
    ui,
};
use gtk::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
pub use visits::Lookup;

struct Hidden {
    task: Conversation,
    page: ui::Page,
    web: crate::chat::Web,
    host: Option<crate::tabs::Host>,
}

#[derive(Default)]
pub struct Tasks {
    pub requests: HashMap<u64, u64>,
    server_requests: HashMap<Value, u64>,
    // A turn/start accepted during an account switch still needs a stop.
    retired_turns: HashMap<u64, String>,
    // review/start may return its root just before the interruptible
    // child arrives. Keep the pair until the start or completion event.
    retired_reviews: HashMap<String, String>,
    pages: BTreeMap<u64, Hidden>,
    order: Vec<u64>,
    closed: Vec<tabbing::Closed>,
    // with_hidden temporarily parks the primary page outside pages.
    parked_connection: bool,
    parked_queue_bytes: usize,
    pub refresh_chat_cache: bool,
    pub sync_chat_controls: bool,
    pub refresh_recent: bool,
    next: u64,
    pub navigation: u64,
    visits: visits::Visits,
    reveal_pending: Option<(bool, String, Option<String>)>,
    pub badges: Vec<gtk::Label>,
}

impl Request {
    pub fn local(&self) -> bool {
        matches!(
            self,
            Self::Image(..)
                | Self::Access(_)
                | Self::Adjust(_)
                | Self::Goal(_)
                | Self::Memory(_)
                | Self::Agents(_)
                | Self::Terminals(_)
                | Self::Tools(_)
                | Self::Skills(_)
                | Self::Suggest(..)
                | Self::Attach
                | Self::PreparePlan(_)
                | Self::Turn
                | Self::ConfigureReview
                | Self::StartReview
                | Self::Compact
                | Self::History(_)
                | Self::Reload
                | Self::Flow(_)
                | Self::ServerQueue(_)
                | Self::QueueCheck(..)
                | Self::Stop(..)
                | Self::Steer { .. }
                | Self::BudgetSteer(_)
        )
    }
}
impl Conversation {
    fn retain(&self, page: &ui::Page) -> bool {
        self.id.is_some()
            && (self.phase != Phase::Idle
                || self.interrupted
                || self.goal.retain()
                || self.id.as_ref().is_some_and(|id| self.flow.queued(id))
                || page.approvals.property::<bool>("visible")
                || page.questions.widget().property::<bool>("visible"))
    }
    pub(crate) fn badge(&self, page: &ui::Page) -> &'static str {
        if page.questions.widget().property::<bool>("visible") {
            "ANSWER"
        } else if page.approvals.property::<bool>("visible") {
            "REVIEW"
        } else if self.phase == Phase::Stopping {
            "STOPPING"
        } else if self.goal.running() {
            "GOAL"
        } else if matches!(self.phase, Phase::Running | Phase::Starting) {
            "RUNNING"
        } else if self.interrupted {
            "CHECK"
        } else if self.id.as_ref().is_some_and(|s| self.flow.queued(s)) {
            "QUEUED"
        } else if crate::drafts::Drafts::editor(self, page) {
            "DRAFT"
        } else {
            ""
        }
    }
}
impl Hidden {
    fn row(&self) -> Value {
        json!({"id":self.task.id,"name":self.page.title.text().as_str(),"cwd":self.task.path})
    }
}
impl Client {
    pub fn has_background_task(&self, id: &str) -> bool {
        self.tasks.by_thread(id).is_some()
    }
    pub(crate) fn other_draft_pages(
        &self,
    ) -> impl Iterator<Item = (&Conversation, &ui::Page, &crate::chat::Web)> {
        self.tasks
            .pages
            .values()
            .map(|h| (&h.task, &h.page, &h.web))
    }
    pub fn has_other_chat_connection(&self) -> bool {
        self.tasks.parked_connection || self.tasks.pages.values().any(|slot| slot.web.started())
    }
    pub fn other_pages(&self) -> impl Iterator<Item = (&Conversation, &ui::Page)> {
        self.tasks.pages.values().map(|h| (&h.task, &h.page))
    }
    pub fn has_other_work(&self, id: &str) -> bool {
        self.tasks.by_thread(id).is_some() || self.drafts.has(false, Some(id))
    }
    pub fn other_queue_bytes(&self) -> usize {
        self.tasks.parked_queue_bytes.saturating_add(
            self.tasks
                .pages
                .values()
                .map(|h| h.task.flow.bytes(None))
                .sum(),
        )
    }
    pub fn uses_reserve(&self) -> bool {
        self.active.budget.reserve.is_some()
            || self
                .tasks
                .pages
                .values()
                .any(|h| h.task.budget.reserve.is_some())
    }
    pub fn can_navigate(&self) -> bool {
        !self.web.holding() && self.can_switch_tab()
    }
    fn can_switch_tab(&self) -> bool {
        // A tab switch parks the page intact. A Recent navigation can replace it.
        (!self.web.holding() || self.web.pending == Some(crate::chat::Action::Send))
            && self.active.phase != Phase::Loading
            && (self.active.phase == Phase::Idle || self.active.id.is_some())
            && !self
                .pending
                .values()
                .any(|r| matches!(r, Request::Manage(_) | Request::Batch(_)))
    }

    pub fn retire_requests(&mut self, page: u64) {
        self.tasks.requests.retain(|rpc, p| {
            if *p == page {
                self.pending.remove(rpc);
                false
            } else {
                true
            }
        });
        self.tasks.server_requests.retain(|_, owner| *owner != page);
    }
    pub fn retire_steers(&mut self) {
        let page = self.active.tx.page;
        self.tasks.requests.retain(|rpc, owner| {
            if *owner == page
                && matches!(
                    self.pending.get(rpc),
                    Some(Request::Steer { .. } | Request::BudgetSteer(_))
                )
            {
                self.pending.remove(rpc);
                return false;
            }
            true
        });
    }
    fn end_local_session(&mut self) {
        let page = self.active.tx.page;
        if !self.active.incoming {
            self.pause_goal(true);
            if self.active.phase == Phase::Starting
                && let Some(id) = &self.active.id
            {
                for (&rpc, &owner) in &self.tasks.requests {
                    if owner == page
                        && matches!(
                            self.pending.get(&rpc),
                            Some(Request::Turn | Request::StartReview)
                        )
                    {
                        self.tasks.retired_turns.insert(rpc, id.clone());
                    }
                }
            }
            if self.active.code_review.is_some()
                && let (Some(root), Some(thread)) = (&self.active.turn, &self.active.id)
                && self.active.stop_id() == Some(root.as_str())
            {
                self.tasks
                    .retired_reviews
                    .insert(root.clone(), thread.clone());
            }
            if self.active.phase == Phase::Running {
                self.interrupt();
            }
        }
        self.active.browser.reset();
        self.active.goal.reset();
        self.active.picker.reset();
        self.active.terminals.reset();
        self.active.git_changes.reset();
        self.active.agents.reset();
        self.active.memory.reset();
        self.active.flow.close_manager();
        self.active.tools.reset();
        self.active.skills.reset();
        self.retire_requests(page);
    }
    pub fn change_account(&mut self) {
        self.native.close();
        self.close_console();
        self.flush_recovery();
        self.recovery = Default::default();
        self.board.close();
        self.stats.close();
        self.export.reset();
        self.prompts.reset();
        self.bookmarks.reset();
        self.sections.reset();
        self.batch.reset();
        self.decisions.reset();
        self.ui.history_search.reset();
        self.tasks.visits = Default::default();
        self.tasks.reveal_pending = None;
        self.tasks.navigation += 1;
        self.index_serial += 1;
        self.children = Default::default();
        self.ui.remote.phone.account(None);
        self.identity = Value::Null;
        self.inbox = inbox::Inbox {
            limit: 40,
            ..Default::default()
        };
        self.active.receipts.reset_account();
        self.browser_threads.clear();
        self.drafts.clear();
        for key in self.tasks.pages.keys().copied().collect::<Vec<_>>() {
            self.with_hidden(key, Self::end_local_session);
        }
        self.close_tab_windows();
        self.tasks.order.clear();
        self.tasks.closed.clear();
        self.tasks.pages.clear();
        self.end_local_session();
        self.pending
            .retain(|_, r| !matches!(r, Request::Manage(_) | Request::Batch(_) | Request::Models));
        self.models.clear();
        self.reset_management();
        self.web.disconnect();
        self.web.clear();
        self.web.active = false;
        self.ui.remote.account(&Value::Null);
        self.ui.sign_in.offline();
        self.ui.usage.unavailable();
        self.ui.account.set_tooltip_text(None);
        // Discard editor history as well as staged text. Late callbacks and
        // outstanding file pickers retain only the old page's routing key.
        let blank = self.blank_page();
        self.enter_page(blank, false);
        self.init_page();
        self.ui.show_chat(false);
        self.ui.prompt.grab_focus();
        self.render_list();
    }
    pub(crate) fn phone_tab(&mut self, row: Option<Value>) -> String {
        let next = self.blank_page();
        let key = next.task.tx.page;
        let id = next.task.phone_id.clone();
        self.tasks.order.push(key);
        self.tasks.pages.insert(key, next);
        self.with_hidden(key, |c| {
            c.init_page();
            if let Some(row) = row {
                c.load_row(row)
            } else {
                c.set_product(false);
                c.ui.show_chat(false)
            }
            c.sync()
        });
        self.sync_tabs();
        id
    }
    fn blank_page(&mut self) -> Hidden {
        self.tasks.next += 1;
        let tx = self.active.tx.for_page(self.tasks.next + 1);
        let page = ui::Page::new(&self.ui.window, &self.ui.account, &tx);
        let task = Conversation::new(
            &page,
            tx,
            self.active.receipts.fork(),
            self.bookmarks.clone(),
            self.prefs.clone(),
        );
        Hidden {
            task,
            page,
            web: Default::default(),
            host: None,
        }
    }
    fn init_page(&mut self) {
        self.ui.set_choice(
            &self.ui.review,
            None,
            u32::from(self.active.composer.manual),
        );
        self.fill_models();
        self.ui.project("");
    }

    // Handling an event for a hidden turn never remounts widgets or changes
    // the selected conversation, ChatGPT browser, or foreground usage rail.
    pub(crate) fn with_hidden(&mut self, key: u64, f: impl FnOnce(&mut Client)) {
        let Some(mut slot) = self.tasks.pages.remove(&key) else {
            return;
        };
        let host = slot.host.as_ref().map(|h| h.window.clone());
        let parent = host.map(|w| std::mem::replace(&mut self.ui.window, w));
        let state = (self.foreground, self.popout, self.tasks.parked_connection);
        self.tasks.parked_connection |= self.web.started();
        // The foreground page temporarily leaves both active and pages.
        let parked = self.tasks.parked_queue_bytes;
        self.tasks.parked_queue_bytes = parked.saturating_add(self.active.flow.bytes(None));
        self.foreground = false;
        self.popout = parent.is_some();
        std::mem::swap(&mut self.web, &mut slot.web);
        std::mem::swap(&mut self.active, &mut slot.task);
        std::mem::swap(&mut self.ui.page, &mut slot.page);
        f(self);
        std::mem::swap(&mut self.ui.page, &mut slot.page);
        std::mem::swap(&mut self.active, &mut slot.task);
        (self.foreground, self.popout, self.tasks.parked_connection) = state;
        if let Some(window) = parent {
            self.ui.window = window;
        }
        std::mem::swap(&mut self.web, &mut slot.web);
        self.tasks.parked_queue_bytes = parked;
        self.tasks.pages.insert(key, slot);
    }
    pub fn check_other_budgets(&mut self) {
        let keys: Vec<_> = self
            .tasks
            .pages
            .iter()
            .filter(|(_, h)| h.task.budget.reserve.is_some())
            .map(|(&k, _)| k)
            .collect();
        for key in keys {
            self.with_hidden(key, Self::enforce);
        }
        self.refresh_badges();
    }
    fn request_owner(&mut self, v: &Value) -> Option<u64> {
        let Some(method) = v["method"].as_str() else {
            return self.tasks.requests.remove(&v["id"].as_u64()?);
        };
        let p = &v["params"];
        if method == "serverRequest/resolved" {
            return self.tasks.server_requests.remove(&p["requestId"]);
        }
        if matches!(
            method,
            "thread/readState/changed" | "thread/started" | "thread/section/changed"
        ) {
            return None;
        }
        let owner = p["threadId"]
            .as_str()
            .and_then(|id| self.tasks.by_thread(id));
        if !v["id"].is_null() {
            self.tasks
                .server_requests
                .insert(v["id"].clone(), owner.unwrap_or(self.active.tx.page));
        }
        owner
    }
    pub fn dispatch(&mut self, e: Event) {
        match &e {
            Event::Rpc(epoch, _)
            | Event::RemoteConflict(epoch)
            | Event::Offline(epoch)
            | Event::ConnectTimeout(epoch)
                if !self.server.current(*epoch) =>
            {
                return;
            }
            Event::Rpc(_, v) if !self.ready && !v["method"].is_null() => return,
            _ => {}
        }
        // Read-only phone polls must not invalidate the entire GTK layout.
        if let Event::Companion(crate::companion::Action::Request(_, ref request, _)) = e
            && matches!(string(&request["op"]), "state" | "download")
        {
            return self.event(e);
        }
        // Terminal traffic is independent of task state. Avoid redrawing
        // every sidebar badge, approval, composer and task for each key.
        if let Event::Console(a) = &e
            && a.input_only()
        {
            return self.console_action(a.clone());
        }
        if let Event::Rpc(_, v) = &e
            && v["method"].is_null()
            && v["error"].is_null()
            && let Some(rpc) = v["id"].as_u64()
            && matches!(self.pending.get(&rpc),Some(Request::Console(op)) if op.acknowledgement())
        {
            self.pending.remove(&rpc);
            return;
        }
        if let Event::Rpc(_, v) = &e
            && matches!(string(&v["method"]), "turn/started" | "turn/completed")
            && !self.tasks.retired_reviews.is_empty()
        {
            let p = &v["params"];
            let turn = string(&p["turn"]["id"]);
            let root = p["turn"]["rootTurnId"].as_str().unwrap_or(turn);
            if !turn.is_empty()
                && self
                    .tasks
                    .retired_reviews
                    .get(root)
                    .is_some_and(|id| p["threadId"] == *id)
            {
                self.tasks.retired_reviews.remove(root);
                if v["method"] == "turn/started" {
                    self.serial += 1;
                    self.server
                        .send(json!({"method":"turn/interrupt","id":self.serial,
                        "params":{"threadId":p["threadId"],"turnId":turn}}));
                }
                return;
            }
        }
        if let Event::Rpc(_, v) = &e
            && v["method"].is_null()
            && let Some(rpc) = v["id"].as_u64()
            && let Some(thread) = self.tasks.retired_turns.remove(&rpc)
        {
            if let Some(turn) = v["result"]["turn"]["id"].as_str().filter(|s| !s.is_empty()) {
                // There is no longer a matching UI page for this response.
                if v["result"]["reviewThreadId"] == thread {
                    self.tasks
                        .retired_reviews
                        .insert(turn.to_owned(), thread.clone());
                }
                self.serial += 1;
                self.server
                    .send(json!({"method":"turn/interrupt","id":self.serial,
                    "params":{"threadId":thread,"turnId":turn}}));
            }
            return;
        }
        let (page, e) = match e {
            Event::From(key, e) => (Some(key), *e),
            Event::Rpc(_, ref v) => (self.request_owner(v), e),
            _ => (None, e),
        };
        if matches!(
            e,
            Event::Edit | Event::UsePlan(_) | Event::RemovePlan | Event::Tab(_) | Event::Send
        ) {
            self.schedule_recovery();
        }
        let update = match &e {
            Event::Rpc(_, v) => {
                !v["id"].is_null()
                    || matches!(
                        string(&v["method"]),
                        "serverRequest/resolved"
                            | "turn/started"
                            | "turn/completed"
                            | "thread/started"
                            | "thread/goal/updated"
                            | "thread/goal/cleared"
                            | "thread/readState/changed"
                            | "thread/name/updated"
                            | "account/updated"
                    )
            }
            _ => true,
        };
        if let Some(key) = page.filter(|p| *p != self.active.tx.page) {
            self.with_hidden(key, |c| c.event(e));
        } else {
            self.event(e);
        }
        if std::mem::take(&mut self.tasks.refresh_chat_cache) {
            self.each_page(|c| {
                if (crate::chat::native::registered() || !c.web.started())
                    && !c.native.connected()
                    && !c.native.signing_in()
                {
                    c.discard_native_response();
                    c.web.disconnect();
                }
                if c.web.active {
                    if !c.web.loaded && c.web.id.is_some() {
                        c.reset_chat_title();
                        c.ui.recall.reset();
                        c.web.window_end = None;
                        c.web_render(false);
                        if c.native.using_plan()
                            && c.web.id.as_ref().is_some_and(|id| id.starts_with("plan-"))
                        {
                            c.native_open();
                        }
                    }
                    c.web_sync();
                }
            });
            self.tasks.refresh_recent = true;
        }
        if std::mem::take(&mut self.tasks.sync_chat_controls) {
            self.each_page(|c| {
                if c.web.active {
                    c.web_sync();
                }
            });
        }
        if std::mem::take(&mut self.tasks.refresh_recent) {
            self.render_list();
        }
        if update {
            if self.can_navigate()
                && let Some((web, id, query)) = self.tasks.reveal_pending.take()
            {
                self.reveal(web, &id, query);
            }
            self.refresh_badges();
        }
    }

    pub fn discard_transport_requests(&mut self) {
        self.cancel_restore();
        self.tasks.navigation += 1;
        self.tasks.requests.clear();
        self.tasks.server_requests.clear();
        self.tasks.retired_turns.clear();
        self.tasks.retired_reviews.clear();
        self.tasks.reveal_pending = None;
        self.pending.clear();
    }
    pub fn each_page(&mut self, f: fn(&mut Self)) {
        for key in self.tasks.pages.keys().copied().collect::<Vec<_>>() {
            self.with_hidden(key, f);
        }
        f(self);
    }
    // Idle chats use lightweight snapshots. Retain the entire page only when
    // work can still arrive or an interactive request needs the user's input.
    fn parkable(&self) -> bool {
        !self.active.retain(&self.ui.page)
    }
    fn enter_page(&mut self, mut target: Hidden, keep_current: bool) {
        self.decisions.close();
        self.ui.progress.dismiss();
        self.active.picker.close();
        self.active.terminals.reset();
        self.active.git_changes.reset();
        self.active.agents.reset();
        self.active.memory.reset();
        self.active.flow.close_manager();
        self.active.tools.reset();
        self.active.skills.reset();
        self.ui.preview.leave_workspace();
        self.ui.suggestions.reset();
        let key = self.active.tx.page;
        self.tasks.closed.retain(|e| e.page != target.task.tx.page);
        if !self.tasks.order.contains(&target.task.tx.page)
            && let Some(place) = self.tasks.order.iter_mut().find(|p| **p == key)
        {
            *place = target.task.tx.page;
        }
        std::mem::swap(&mut self.web, &mut target.web);
        if !keep_current && target.web.started() && !self.web.started() {
            self.web = std::mem::take(&mut target.web);
        }
        std::mem::swap(&mut self.active, &mut target.task);
        std::mem::swap(&mut self.ui.page, &mut target.page);
        if keep_current {
            self.tasks.pages.insert(key, target);
        } else {
            self.retire_requests(key);
        }
        self.ui.mount();
    }
    fn collect_idle(&mut self) {
        let keys: Vec<_> = self
            .tasks
            .pages
            .iter()
            .filter(|(key, h)| {
                !self.tasks.order.contains(key)
                    && h.host.is_none()
                    && !h.task.retain(&h.page)
                    && !h.web.holding()
            })
            .map(|(&key, _)| key)
            .collect();
        for key in keys {
            let mut parked = false;
            self.with_hidden(key, |c| {
                parked = c.drafts.park(c);
                if parked {
                    c.active.browser.reset();
                }
            });
            if parked {
                self.tasks.pages.remove(&key);
                self.retire_requests(key);
            }
        }
    }
    pub fn navigate(&mut self, row: Option<Value>) {
        let web = row.as_ref().is_some_and(inbox::web);
        self.change_page(row, web, None, None);
    }
    fn change_page(
        &mut self,
        row: Option<Value>,
        web: bool,
        direction: Option<bool>,
        bookmark: Option<String>,
    ) {
        if !self.foreground {
            return;
        }
        self.board.close();
        self.stats.close();
        if !self.can_navigate() {
            self.reselect();
            return;
        }
        self.tasks.navigation += 1;
        let id = row.as_ref().and_then(|r| r["id"].as_str());
        if !web
            && !self.ready
            && id.is_some_and(|id| {
                self.tasks.by_thread(id).is_none() && self.active.id.as_deref() != Some(id)
            })
        {
            self.ui
                .message("Reconnect to load saved messages  ·  Ctrl+Shift+L", true);
            self.reselect();
            return;
        }
        if web == self.web.active && id == self.current_id() {
            self.ui.set_expanded(false);
            self.ui.dismiss_drawer();
            self.ui.prompt.grab_focus();
            if let Some(key) = bookmark {
                self.start_bookmark(key)
            } else {
                self.active.receipts.revisit(web, id);
                self.viewed();
            }
            return;
        }
        let target = id.and_then(|id| self.tasks.by_chat(web, id));
        if let Some(key) = target
            && self.tabs_contain(key)
        {
            self.select_tab(key);
            if let Some(name) = bookmark
                && self.active.tx.page == key
            {
                self.start_bookmark(name);
            }
            return;
        }
        let previous = self.departure();
        let keep = !self.parkable();
        if !keep {
            if !self.drafts.park(self) {
                self.reselect();
                return;
            }
            self.reset();
        }
        self.tasks.visits.commit(
            previous,
            direction,
            target.is_none() && !web && id.is_some(),
        );
        self.web.active = false;
        if let Some(target) = target.and_then(|k| self.tasks.pages.remove(&k)) {
            self.enter_page(target, keep);
            self.ui.prompt.grab_focus();
            if let Some(key) = bookmark {
                self.start_bookmark(key)
            } else {
                self.active.receipts.revisit(web, id);
                self.viewed();
            }
        } else {
            if keep {
                let blank = self.blank_page();
                self.enter_page(blank, true);
                self.init_page();
            }
            if let Some(row) = row {
                self.load_row(row);
                if let Some(key) = bookmark {
                    self.start_bookmark(key)
                }
            } else {
                self.set_product(web);
                self.drafts.clone().restore(self);
                self.ui.show_chat(false);
                self.ui.prompt.grab_focus();
            }
        }
        self.collect_idle();
        self.render_list();
        self.sync();
    }
    fn current_id(&self) -> Option<&str> {
        if self.web.active {
            self.web.id.as_deref()
        } else {
            self.active.id.as_deref()
        }
    }
    fn reselect(&self) {
        let current = self.current_id();
        self.ui.list.unselect_all();
        if let Some(i) = self
            .chats
            .iter()
            .position(|row| inbox::web(row) == self.web.active && row["id"].as_str() == current)
        {
            self.ui
                .list
                .select_row(self.ui.list.row_at_index(i as i32).as_ref());
        }
    }
    pub fn row_key(&self, row: &Value) -> String {
        let prefix = if self.inbox.archived {
            "archive"
        } else if inbox::web(row) {
            "web"
        } else {
            "native"
        };
        format!("{}-{}-{}", prefix, self.login, string(&row["id"]))
    }
    fn highlight(&mut self, id: &str, query: Option<&str>) {
        if self.web.active || self.current_id() != Some(id) {
            return;
        }
        if let Some(term) = query {
            self.cancel_restore();
            self.ui
                .find
                .seek_target(term, self.ui.history_search.take_target(id, term));
            if self.active.phase == Phase::Idle
                && !self.active.goal.running()
                && self
                    .ui
                    .find
                    .load_next(!self.active.older.is_null(), &self.ui.follow)
            {
                self.history(true);
            }
        }
    }
    pub fn reveal(&mut self, web: bool, id: &str, query: Option<String>) {
        if let Some(k) = self.tasks.by_chat(web, id)
            && self.tasks.pages.get(&k).is_some_and(|s| s.host.is_some())
        {
            self.select_tab(k);
            return;
        }
        self.board.close();
        self.stats.close();
        if !self.can_navigate() {
            self.tasks.reveal_pending = Some((web, id.into(), query));
            return;
        }
        // Keep any unsaved Canvas edits. Hiding the pane makes the transcript
        // visible again even on a narrow screen where the preview filled it.
        self.ui.preview.widget().set_visible(false);
        self.ui.progress.dismiss();
        if web == self.web.active && self.current_id() == Some(id) {
            self.ui.set_expanded(false);
            // A notification or search hit for this chat takes precedence
            // over a pending Back lookup or scheduled reading position.
            self.tasks.navigation += 1;
            self.cancel_restore();
            self.ui.dismiss_drawer();
            self.ui.bottom();
            self.highlight(id, query.as_deref());
            self.viewed();
            return;
        }
        let row = if web {
            None
        } else {
            self.tasks.find(id).map(Hidden::row)
        }
        .or_else(|| {
            self.chats
                .iter()
                .find(|r| !self.inbox.archived && inbox::web(r) == web && r["id"] == id)
                .cloned()
        });
        if let Some(row) = row {
            self.navigate(Some(row));
            self.highlight(id, query.as_deref());
        } else if web {
            if let Some(row) = self.inbox.live.get(id).cloned() {
                let mut row = row;
                row["product"] = json!("chatgpt");
                self.navigate(Some(row));
            } else {
                self.ui
                    .message("Refresh ChatGPT history to locate this chat.", false);
            }
        } else if self.ready && inbox::valid_id(id) {
            self.tasks.navigation += 1;
            self.request(Request::Locate(self.login,id.into(),self.tasks.navigation,query),"thread/list",
                json!({"limit":1,"archived":false,"currentAccountOnly":true,"modelProviders":[],"includedThreadIds":[id]}));
        }
    }
    pub fn located(&mut self, id: &str, epoch: u64, result: &Value, query: Option<&str>) {
        if self.tasks.navigation != epoch {
            return;
        }
        if let Some(row) = crate::transcript::items(&result["data"])
            .iter()
            .find(|r| !inbox::web(r) && r["id"] == id && r["archived"] != true)
        {
            self.active.receipts.update(id, &result["readStates"][id]);
            self.navigate(Some(row.clone()));
            self.highlight(id, query);
        } else {
            self.ui
                .message("This chat is no longer available in Recent.", false);
        }
    }
    pub fn cycle(&mut self, back: bool) {
        if self.tasks.order.len() > 1 {
            if let Some(k) = cycle_key(&self.tasks.order, self.active.tx.page, back) {
                self.select_tab(k);
            }
            return;
        }
        let mut order: Vec<_> = self.tasks.pages.keys().copied().collect();
        order.push(self.active.tx.page);
        order.sort_unstable();
        let k = cycle_key(&order, self.active.tx.page, back);
        if let Some(slot) = k.and_then(|key| self.tasks.pages.get(&key)) {
            if slot.host.is_some() || slot.task.id.is_none() {
                self.select_tab(slot.task.tx.page);
            } else {
                self.navigate(Some(slot.row()));
            }
        }
    }

    pub fn add_live_rows(&self, rows: &mut Vec<Value>) {
        if self.inbox.archived || self.inbox.scope.is_some() {
            return;
        }
        let q = self.inbox.query.to_lowercase();
        let mut include = |mut row: Value| {
            if rows.iter().any(|r| !inbox::web(r) && r["id"] == row["id"])
                || !title(&row).to_lowercase().contains(&q)
            {
                return;
            }
            if self.inbox.pins.contains(false, string(&row["id"])) {
                row["pinned"] = Value::Bool(true);
            }
            let n = rows.iter().take_while(|r| r["pinned"] == true).count();
            rows.insert(n, row);
        };
        for row in self.drafts.empty_rows() {
            include(row);
        }
        for slot in self.tasks.pages.values() {
            if slot.task.id.is_some() {
                include(slot.row());
            }
        }
        if self.active.id.is_some()
            && (self.active.phase != Phase::Idle
                || (crate::drafts::Drafts::empty_thread(self) && crate::drafts::Drafts::live(self)))
        {
            include(
                json!({"id":self.active.id,"name":self.ui.title.text().as_str(),"cwd":self.active.path}),
            );
        }
    }
    pub fn refresh_badges(&self) {
        if !self.foreground {
            return;
        }
        let mut running = usize::from(
            self.active.retain(&self.ui.page)
                || self.active.phase == Phase::Starting
                || self.web.holding(),
        );
        let menu = self
            .tasks
            .pages
            .values()
            .filter_map(|h| {
                running += usize::from(
                    h.web.holding() || (h.task.id.is_none() && h.task.phase != Phase::Idle),
                );
                let id = h.task.id.clone()?;
                let state = h.task.badge(&h.page);
                running += usize::from(h.task.retain(&h.page));
                let unread = self.active.receipts.unread(false, &id);
                Some(crate::task_menu::Item {
                    id,
                    unread,
                    name: h.page.title.text().into(),
                    state: match (state, unread) {
                        ("", true) => "UNREAD",
                        ("", false) => "IDLE",
                        _ => state,
                    },
                })
            })
            .collect();
        let drafts = crate::drafts::Drafts::count(self);
        if self.ui.attachments.pending() || self.other_pages().any(|(_, p)| p.attachments.pending())
        {
            running += 1;
        }
        self.ui
            .switcher
            .sync(menu, running + usize::from(self.console.busy()), drafts);
        self.sync_tabs();
        self.refresh_board();
        self.refresh_activity();
        for (row, badge) in self.chats.iter().zip(&self.tasks.badges) {
            let web = inbox::web(row);
            let id = string(&row["id"]);
            let state = if self.inbox.archived {
                ""
            } else if !web && self.active.id.as_deref() == Some(id) {
                self.active.badge(&self.ui.page)
            } else if !web && let Some(h) = self.tasks.find(id) {
                h.task.badge(&h.page)
            } else if self.drafts.has(web, Some(id)) {
                "DRAFT"
            } else {
                ""
            };
            if badge.text().as_str() != state {
                badge.set_text(state);
                if matches!(state, "ANSWER" | "REVIEW" | "CHECK") {
                    badge.add_css_class("waiting");
                } else {
                    badge.remove_css_class("waiting");
                }
            }
            badge.set_visible(!state.is_empty());
        }
        self.refresh_recent();
    }
    pub fn fill_models(&mut self) {
        let mut names = vec!["Default model"];
        names.extend(
            self.models
                .iter()
                .map(|m| m["displayName"].as_str().unwrap_or(string(&m["model"]))),
        );
        let choice = self.active.composer.model_index(&self.models);
        self.ui.set_choice(&self.ui.model, Some(&names), choice);
        self.efforts();
    }
    fn load_row(&mut self, row: Value) {
        if let Some(id) = row["id"].as_str() {
            self.remove_closed_chat(inbox::web(&row), id);
        }
        if inbox::web(&row) {
            self.web_open(&row);
            self.drafts.clone().restore(self);
            self.sync();
            return;
        }
        self.set_product(false);
        let thread = string(&row["id"]);
        self.active.browser_registered = self.browser_threads.contains(thread);
        self.active.id = Some(thread.to_owned());
        self.active.receipts.opening(thread);
        self.active.budget = budget::Budget::open(thread);
        self.active.path = string(&row["cwd"]).into();
        let path = std::path::Path::new(&self.active.path);
        self.active.automatic = path.starts_with(self.ui.workspaces.root())
            && path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("chat-"));

        self.ui.title.set_text(&title(&row));
        self.ui.project(if self.active.automatic {
            ""
        } else {
            &self.active.path
        });
        self.ui.folder.set_tooltip_text(Some(&self.active.path));
        self.ui.show_chat(true);
        self.active.log.bind_thread(&self.active.id);
        self.active
            .log
            .context(Some(&self.active.path), &self.active.tx);

        self.drafts.clone().restore(self);
        self.goal_read();
        self.history(false);
    }
}
impl Tasks {
    fn by_thread(&self, id: &str) -> Option<u64> {
        self.pages
            .iter()
            .find_map(|(&k, h)| (h.task.id.as_deref() == Some(id)).then_some(k))
    }
    fn find(&self, id: &str) -> Option<&Hidden> {
        self.by_thread(id).and_then(|k| self.pages.get(&k))
    }
}
pub fn different_account(old: &Value, new: &Value) -> bool {
    if !old.is_object() {
        return false;
    }
    let previous = &old["workspaceRouting"]["chatgptAccountId"];
    old["account"]["type"] != new["account"]["type"]
        || old["userId"] != new["userId"]
        || (previous.is_string() && previous != &new["workspaceRouting"]["chatgptAccountId"])
}
fn cycle_key(order: &[u64], current: u64, back: bool) -> Option<u64> {
    let pos = order.iter().position(|&i| i == current)?;
    if order.len() < 2 {
        return None;
    }
    Some(order[(pos + if back { order.len() - 1 } else { 1 }) % order.len()])
}
#[cfg(test)]
mod tests {
    #[test]
    fn same_owner_discovery_preserves_page_but_another_workspace_does_not() {
        use super::different_account;
        use serde_json::json;
        let user = json!({"userId":"a","account":{"type":"chatgpt"}});
        let mut routed = user.clone();
        routed["workspaceRouting"] = json!({"chatgptAccountId":"one"});
        assert!(!different_account(&json!(null), &user));
        assert!(!different_account(&user, &routed));
        let mut other = routed.clone();
        other["workspaceRouting"]["chatgptAccountId"] = json!("two");
        assert!(different_account(&routed, &other));
        assert!(different_account(&routed, &json!({"account":null})));
        other["userId"] = json!("b");
        assert!(different_account(&user, &other));
    }
    #[test]
    fn cycle_wraps_both_directions() {
        use super::cycle_key;
        assert_eq!(cycle_key(&[1, 3, 7], 7, false), Some(1));
        assert_eq!(cycle_key(&[1, 3, 7], 1, true), Some(7));
        assert_eq!(cycle_key(&[1], 1, true), None);
    }
}
