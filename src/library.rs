use crate::{
    Client, Event, Phase, Request,
    chat::{Action, Input},
    emit, inbox,
    transcript::{items, string, title},
    ui,
};
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::time::Duration;

mod filter;
pub use filter::RecentFilter;

impl Client {
    pub fn reset_chat_title(&self) {
        let Some(id) = self.web.id.as_deref() else {
            return;
        };
        let row = self
            .inbox
            .live
            .get(id)
            .or_else(|| self.inbox.imported.get(id))
            .or_else(|| {
                self.inbox
                    .site
                    .iter()
                    .chain(&self.inbox.catalog)
                    .find(|r| r["id"] == id)
            });
        self.ui
            .title
            .set_text(&row.map(title).unwrap_or_else(|| "ChatGPT chat".into()));
    }
    pub fn clear_chat_copies(&mut self) {
        self.inbox.site.clear();
        self.inbox.live.clear();
        self.ui.history_search.local_changed();
        // Wait until dispatch restores the primary page, including requests
        // made in a detached window. Purge stale messages from every tab.
        self.tasks.refresh_chat_cache = true;
    }
    pub fn render_list(&mut self) {
        if !self.foreground {
            self.tasks.refresh_recent = true;
            return;
        }
        self.ui.section_bar.set_visible(self.inbox.scope.is_some());
        if let Some(scope) = &self.inbox.scope {
            self.ui.section_label.set_text(&scope.name);
            self.ui.section_label.set_tooltip_text(Some(&scope.name));
        }
        if self.inbox.archived
            || (self.inbox.scope.is_some()
                && matches!(
                    self.inbox.filter,
                    inbox::Filter::Codex | inbox::Filter::ChatGpt
                ))
        {
            self.inbox.filter = inbox::Filter::All;
        }
        self.ui.recent_filter.configure(&self.inbox);
        let (mut rows, extra) = self.inbox.project(|row| self.recent_match(row));
        self.inbox.extra = extra;
        self.add_live_rows(&mut rows);
        self.tasks.badges.clear();
        if self.ui.list.focus_child().is_some() {
            self.ui.prompt.grab_focus();
        }
        self.ui.list.set_placeholder(None::<&gtk::Widget>);
        while let Some(row) = self.ui.list.first_child() {
            self.ui.list.remove(&row);
        }
        if self.inbox.filter != inbox::Filter::All
            || (self.inbox.scope.is_some() && rows.is_empty())
        {
            self.ui
                .list
                .set_placeholder(Some(&ui::label("No matching chats", "minor")));
        } else if self.inbox.archived && rows.is_empty() {
            self.ui
                .list
                .set_placeholder(Some(&ui::label("No archived chats", "minor")));
        }
        let now = glib::DateTime::now_local()
            .map(|t| t.to_unix())
            .unwrap_or_default();
        for (index, row) in rows.iter_mut().enumerate() {
            let web = inbox::web(row);
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            line.set_widget_name(&self.row_key(row));
            let name = title(row);
            let source = if web { "ChatGPT" } else { "Codex" };
            let tip = if web {
                format!("{source}  ·  {name}")
            } else {
                format!("{source}  ·  {name}\n{}", string(&row["cwd"]))
            };
            let tip = if let Some(name) = row["section"]["name"].as_str() {
                format!("{tip}\nSection · {name}")
            } else {
                tip
            };
            line.set_tooltip_text(Some(&tip));
            line.update_property(&[gtk::accessible::Property::Label(&tip)]);
            line.append(&ui::product_icon(web));
            line.append(&ui::short(&name));
            let badge = ui::label("", "task-badge");
            line.append(&badge);
            self.tasks.badges.push(badge.clone());
            let age = now.saturating_sub(inbox::when(row));
            let when = match age {
                _ if inbox::when(row) <= 0 => String::new(),
                ..60 => "now".into(),
                60..3600 => format!("{}m", age / 60),
                3600..86400 => format!("{}h", age / 3600),
                _ => format!("{}d", age / 86400),
            };
            if index > 0
                && self.inbox.filter == inbox::Filter::All
                && self.inbox.query.is_empty()
                && self.inbox.scope.as_ref().is_some_and(|s| s.id.is_some())
            {
                row["canMoveFirst"] = json!(true);
            }
            crate::management::row_menu(&line, &when, row, self, &badge);
            crate::tabs::middle_click(&line, &self.active.tx, self.row_key(row));
            self.ui.list.append(&line);
            self.paint_receipt(index, web, string(&row["id"]));
            let selected = if web {
                self.web.id.as_deref()
            } else {
                self.active.id.as_deref()
            };
            if selected == Some(string(&row["id"])) {
                self.ui
                    .list
                    .select_row(self.ui.list.row_at_index(index as i32).as_ref());
            }
        }
        self.chats = rows;
        self.refresh_badges();
        self.ui.more.set_visible(
            self.inbox.extra
                || self.native_more()
                || (self.inbox.filter != inbox::Filter::ChatGpt && !self.cursor.is_null()),
        );
        self.ui.more.set_sensitive(true);
        self.ui.forget.set_visible(!self.inbox.imported.is_empty());
        let index = if self.inbox.catalog_error.is_empty() {
            format!("{} desktop chats", self.inbox.catalog.len())
        } else {
            self.inbox.catalog_error.clone()
        };
        self.ui.source_info.set_text(&format!(
            "{index}\n{} imported · {} synced",
            self.inbox.imported.len(),
            self.inbox.site.len()
        ));
    }

    pub fn account_read(&mut self) {
        self.login += 1;
        self.request(
            Request::Account(self.login),
            "account/read",
            json!({"refreshToken":false}),
        );
    }
    pub fn usage_read(&mut self) {
        if self.ready
            && self.identity["account"]["type"] == "chatgpt"
            && !self
                .pending
                .values()
                .any(|r| matches!(r,Request::Usage(n) if *n==self.login))
        {
            self.request(
                Request::Usage(self.login),
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails":true}),
            );
            let (id, tx) = (self.serial, self.active.tx.clone());
            glib::timeout_add_local_once(Duration::from_secs(15), move || {
                emit(&tx, Event::UsageTimeout(id))
            });
        }
    }
    pub fn desktop_read(&mut self) {
        self.index_serial += 1;
        let serial = self.index_serial;
        let data = self.identity.clone();
        let tx = self.active.tx.clone();
        std::thread::spawn(move || {
            emit(&tx, Event::Catalog(serial, crate::catalog::read(&data)));
        });
    }
    pub fn choose_file(&self, import: bool) {
        let tx = self.active.tx.clone();
        let dialog = gtk::FileDialog::builder()
            .title(if import {
                "Import ChatGPT history for this session"
            } else {
                "Preview file"
            })
            .accept_label(if import { "Import" } else { "Preview" })
            .build();
        if import {
            let filter = gtk::FileFilter::new();
            filter.add_suffix("zip");
            filter.add_suffix("json");
            filter.set_name(Some("ChatGPT ZIP or conversations JSON"));
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
        }
        dialog.open(
            Some(&self.ui.window),
            None::<&gio::Cancellable>,
            move |result| {
                if let Ok(f) = result
                    && let Some(path) = f.path()
                {
                    emit(
                        &tx,
                        if import {
                            Event::Chat(Input::Import(path))
                        } else {
                            Event::Preview(path)
                        },
                    );
                }
            },
        );
    }
    pub fn set_product(&mut self, web: bool) {
        if self.foreground && self.web.active != web {
            self.ui.recall.reset();
            self.ui.preview.leave_workspace();
            self.ui.suggestions.reset();
        }
        self.web.active = web;
        self.ui.product(web);
        if web {
            self.ui.browser.set_active(false);
            self.active.log.context(None, &self.active.tx);
        }
        self.ui.message("", false);
        self.ui.prompt.grab_focus();
    }
    pub fn web_sync(&self) {
        let u = &self.ui;
        let idle = self.active.phase == Phase::Idle;
        let sending = self.web.pending == Some(Action::Send);
        let holding = self.web.holding();
        let segments = u.switch.parent().unwrap();
        segments.set_sensitive(idle && !holding && !u.attachments.pending());
        segments.set_tooltip_text(Some("Switch new chat and keep each draft"));
        if self.foreground {
            u.import.set_sensitive(!self.importing);
        }
        if !self.web.active {
            return;
        }
        let native = self.native.uses_native();
        let plan = self.native.using_plan();
        self.sync_plan();
        let local_id = self
            .web
            .id
            .as_ref()
            .is_some_and(|id| id.starts_with("plan-"));
        let text_only = native && !plan;
        u.attachments
            .show_upload_button(plan || (!native && !local_id));
        u.partial.set_visible(plan && self.web.partial.is_some());
        u.partial.set_sensitive(!sending);
        u.plan_usage.set_visible(plan);
        u.plan_delete
            .set_visible(local_id && plan && self.web.loaded);
        u.plan_delete
            .set_sensitive(!self.native.sending() && self.web.pending.is_none());
        u.web_external.set_visible(
            !plan
                && !self
                    .web
                    .id
                    .as_ref()
                    .is_some_and(|id| id.starts_with("plan-")),
        );
        u.chat_tip.set_text(if local_id && !plan {
            "Local session ended"
        } else if plan {
            "Files sent once  ·  20 MiB"
        } else if native {
            "Native chat  ·  Text only"
        } else {
            "Attached files upload on Send"
        });
        u.attachments
            .set_sensitive(!sending && (!text_only || !u.attachments.is_empty()));
        u.spinner
            .set_visible(self.web.busy || self.web.pending.is_some());
        if self.foreground {
            u.new.set_sensitive(!holding);
            u.list.set_sensitive(!holding);
        }
        u.older
            .set_visible(self.web.id.as_deref().is_some_and(|id| {
                self.web
                    .window_end
                    .unwrap_or(usize::MAX)
                    .min(self.inbox.messages(id).len())
                    > self.web.window
            }));
        u.older.set_sensitive(!holding);
        let fresh = self.web.id.is_none();
        let started = self.web.started()
            || self.native.connected()
            || self.web.pending == Some(Action::Connect);
        let live = self.is_chat_signed() && (fresh || self.web.loaded);
        let available = self.web.pending.is_none() && !self.web.busy;
        u.web_window
            .set_visible(started && self.web.switchable && (self.web.signed || self.web.hidden));
        u.web_window.set_sensitive(available);
        u.web_window.set_label(if self.web.hidden {
            "Show browser"
        } else {
            "Hide browser"
        });
        u.web_window.set_tooltip_text(Some(if self.web.hidden {
            "Reopen the temporary ChatGPT browser on this chat"
        } else {
            "Keep this connection running in the background until you disconnect or quit"
        }));
        u.web_refresh
            .set_visible(started && !plan && (!native || self.native.connected()));
        u.web_refresh.set_sensitive(available);
        let copies = !self.inbox.site.is_empty() || !self.inbox.live.is_empty();
        let offline = !started && copies && !self.has_other_chat_connection();
        u.web_offline.set_visible(started && self.is_chat_signed());
        u.web_offline.set_tooltip_text(Some(if native {"Sign out and keep loaded messages in memory until you clear them, reconnect or quit"}else{"Close the temporary browser and keep loaded messages in memory until you clear them, reconnect or quit"}));
        u.web_offline
            .set_sensitive(available && !self.native.sending());
        u.disconnect.set_visible(started || offline);
        u.disconnect.set_tooltip_text(Some(if started && native {
            "Sign out, remove this saved login and clear session copies"
        } else if started {
            "Disconnect, close the temporary browser and clear session copies"
        } else {
            "Clear offline ChatGPT copies from this session"
        }));
        u.disconnect.set_sensitive(
            (!holding || self.web.pending == Some(Action::Connect)) && !self.native.sending(),
        );
        u.plan_connect
            .set_visible(!started && !native && fresh && !self.has_other_chat_connection());
        u.plan_connect.set_sensitive(available);
        u.connect.set_visible(
            !live
                && !plan
                && !self
                    .web
                    .id
                    .as_ref()
                    .is_some_and(|id| id.starts_with("plan-")),
        );
        u.connect
            .set_sensitive(available && !self.native.signing_in());
        u.connect.set_label(if !started && !native {
            "Website"
        } else if !started {
            "Connect"
        } else if self.is_chat_signed() {
            "Load chat"
        } else {
            "Sync chats"
        });
        u.chat_notice.set_text(if self.native.signing_in() {
            "Connecting to ChatGPT…"
        } else if native && sending {
            "ChatGPT  ·  Replying…"
        } else if plan && live {
            if self.native.saving_history() {
                "ChatGPT plan  ·  Local history"
            } else {
                "ChatGPT plan  ·  Temporary"
            }
        } else if plan {
            "Personal chat  ·  Read only"
        } else if native && live {
            "ChatGPT  ·  Native"
        } else if matches!(self.web.pending, Some(Action::Window(_))) {
            "Switching browser…"
        } else if self.web.pending == Some(Action::Offline) {
            "Closing browser…"
        } else if sending && !u.attachments.is_empty() {
            "Uploading to ChatGPT…"
        } else if self.web.busy {
            "ChatGPT is replying…"
        } else if self.web.pending.is_some() {
            "Connecting to ChatGPT…"
        } else if live {
            if self.web.hidden {
                "ChatGPT  ·  Background"
            } else {
                "ChatGPT  ·  Connected"
            }
        } else if self.web.hidden && !self.web.signed {
            "Show browser to sign in"
        } else if self.native.connected() {
            "ChatGPT  ·  Load chat"
        } else if started && !self.web.signed {
            "Sign in in the browser, then sync"
        } else if !fresh
            && !self
                .inbox
                .messages(self.web.id.as_deref().unwrap_or(""))
                .is_empty()
        {
            "ChatGPT  ·  Local copy"
        } else if self
            .web
            .id
            .as_ref()
            .is_some_and(|id| id.starts_with("plan-"))
        {
            "Local session ended  ·  Start a new chat"
        } else if !fresh {
            "ChatGPT  ·  Connect to read"
        } else {
            "ChatGPT  ·  Connect to chat"
        });
        u.prompt.set_editable(!sending);
        if native && sending {
            u.action.set_text("■  STOP");
            u.send.set_sensitive(true);
            u.send.set_tooltip_text(Some(
                "Stop receiving this reply locally. The service may still finish it.",
            ));
            return;
        }
        u.send.set_sensitive(
            available
                && live
                && (!text_only || u.attachments.is_empty())
                && u.attachments.ready()
                && !ui::content(&u.prompt).trim().is_empty(),
        );
        u.action.set_text("▷  SEND");
        u.send
            .set_tooltip_text(Some(if text_only && !u.attachments.is_empty() {
                "Native chat currently supports text only. Remove attachments first."
            } else if native && live {
                "Send through the native connection"
            } else if live {
                "Send to the connected ChatGPT window"
            } else {
                "Connect and sync before sending. Your draft will stay here."
            }));
    }
    pub fn chat_input(&mut self, input: Input) {
        let tx = self.active.tx.clone();
        match input {
            Input::Plan => self.choose_plan(),
            Input::DeleteLocal => self.ask_remove_local(),
            Input::PlanModel => self.choose_plan_model(),
            Input::PlanProfile => self.edit_profile(),
            Input::Partial => self.show_partial(),
            Input::DiscardPartial(n) if self.web.serial == n => {
                self.ui.prompt.grab_focus();
                self.web.partial = None;
                self.web_sync();
            }
            Input::Native(reply) => self.native_reply(*reply),
            Input::Switch(web) => {
                if self.active.id.is_none()
                    && self.web.id.is_none()
                    && self.active.phase == Phase::Idle
                    && !self.web.holding()
                    && web == self.ui.switch.is_active()
                    && web != self.web.active
                {
                    if !self.drafts.park(self) {
                        self.ui.product(self.web.active);
                        return;
                    }
                    self.tasks.navigation += 1;
                    self.proposal(None);
                    self.web.clear();
                    self.set_product(web);
                    self.drafts.clone().restore(self);
                    self.refresh_badges();
                }
            }
            Input::Choose => self.choose_file(true),
            Input::Import(path) => {
                if self.importing {
                    return;
                }
                self.importing = true;
                self.ui.message("Reading ChatGPT export…", false);
                let login = self.login;
                std::thread::spawn(move || {
                    emit(&tx, Event::Imported(login, crate::chat_export::read(&path)))
                });
            }
            Input::Forget => {
                self.inbox.imported.clear();
                self.ui.history_search.local_changed();
                self.tasks.refresh_chat_cache = true;
                self.ui
                    .message("Cleared imported history for this session.", false);
            }
            Input::External
                if self
                    .web
                    .id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("plan-")) =>
            {
                self.ui
                    .message("Local chats have no ChatGPT website link.", false);
            }
            Input::External => {
                let url = if let Some(id) = &self.web.id {
                    if !inbox::valid_id(id) {
                        return;
                    }
                    format!("https://chatgpt.com/c/{id}")
                } else {
                    "https://chatgpt.com/".into()
                };
                if gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>)
                    .is_err()
                {
                    self.ui.message("Could not open the default browser.", true);
                }
            }
            Input::Disconnect if self.native.uses_native() => self.native_disconnect(false),
            Input::Offline if self.native.uses_native() => self.native_disconnect(true),
            Input::Connect | Input::Refresh if self.native.uses_native() => self.native_connect(),
            Input::Disconnect => {
                if !self.web.started() && self.has_other_chat_connection() {
                    return;
                }
                let connected = self.web.started();
                self.web.disconnect();
                self.clear_chat_copies();
                self.ui.message(
                    if connected {
                        "Disconnected from ChatGPT."
                    } else {
                        "Cleared offline ChatGPT copies."
                    },
                    false,
                );
            }
            Input::Offline
                if self.web.active
                    && self.web.started()
                    && self.web.signed
                    && self.web.pending.is_none()
                    && !self.web.busy =>
            {
                self.web.run(Action::Offline, "", &tx);
            }
            Input::Window
                if self.web.active
                    && self.web.started()
                    && self.web.switchable
                    && (self.web.signed || self.web.hidden)
                    && self.web.pending.is_none()
                    && !self.web.busy =>
            {
                self.ui.message("", false);
                self.web.run(Action::Window(!self.web.hidden), "", &tx);
            }
            Input::Connect | Input::Refresh
                if self
                    .web
                    .id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("plan-")) =>
            {
                self.ui
                    .message("Start a new chat before connecting to the website.", false);
            }
            Input::Connect | Input::Refresh => {
                if !self.web.started() && self.has_other_chat_connection() {
                    self.ui.message("ChatGPT is connected in another tab. Disconnect there before switching accounts.",true);
                    return;
                }
                let op = if !self.web.started() {
                    if !self.inbox.site.is_empty() || !self.inbox.live.is_empty() {
                        self.clear_chat_copies();
                    }
                    Action::Connect
                } else if self.web.signed && self.web.id.is_some() {
                    Action::Open
                } else {
                    Action::List
                };
                self.ui.message("", false);
                self.web.run(op, "", &tx);
            }
            Input::Newer(serial) if serial == self.web.serial && self.web.active => {
                if let Some(end) = self.web.window_end
                    && let Some(id) = self.web.id.as_deref()
                {
                    let next = end.saturating_add(32).min(self.inbox.messages(id).len());
                    self.ui.follow.seek();
                    self.web.window_end = Some(next);
                    self.web.window += next.saturating_sub(end);
                    self.web_render(true);
                    self.web_sync();
                }
            }
            Input::Poll(serial)
                if serial == self.web.serial && self.web.active && self.web.busy =>
            {
                self.web.run(Action::Read, "", &tx);
            }
            _ => {}
        }
    }
    pub(super) fn web_search_open(&mut self, id: &str, index: usize, query: &str) {
        let Some(row) = self
            .inbox
            .live
            .get(id)
            .or_else(|| self.inbox.imported.get(id))
        else {
            return;
        };
        if index >= self.inbox.messages(id).len() {
            return;
        }
        if !self.can_navigate() {
            self.ui.message(
                "Wait for the current chat to finish loading or sending, then try again.",
                false,
            );
            return;
        }
        let same = self.web.active && self.web.id.as_deref() == Some(id);
        // Use normal navigation for parked drafts, active Codex tasks, visits
        // and receipts. Only this in-process projection carries a local target.
        self.ui.preview.widget().set_visible(false);
        self.navigate(Some(
            json!({"product":"chatgpt","id":id,"name":title(row),"localSearch":index}),
        ));
        if !self.web.active || self.web.id.as_deref() != Some(id) {
            return;
        }
        self.cancel_restore();
        if same {
            self.web.window_end = Some(index.saturating_add(17));
            self.web.window = 32;
            self.web_render(true);
            self.web_sync();
        }
        self.ui.find.seek_local_message(
            query,
            &format!("message-chatgpt-{index}"),
            &self.ui.follow,
        );
    }
    pub fn web_open(&mut self, row: &Value) {
        self.set_product(true);
        self.web.id = Some(string(&row["id"]).to_owned());
        self.ui.title.set_text(&title(row));
        self.ui.show_chat(true);
        // An older result may be thousands of messages from the end. Render
        // one window around it and offer both directions on demand.
        let local = row["localSearch"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok());
        self.web.window_end = local.map(|index| index.saturating_add(17));
        self.web.window = 32;
        self.web_render(false);
        if self
            .web
            .id
            .as_ref()
            .is_some_and(|id| !self.inbox.messages(id).is_empty())
        {
            self.viewed();
        }
        if self.native.connected() && (local.is_none() || self.native.using_plan()) {
            self.native_open();
        } else if self.web.signed && local.is_none() {
            self.web.run(Action::Open, "", &self.active.tx);
        }
    }
    pub fn web_render(&mut self, keep: bool) {
        self.active.log.reset();
        self.active.log.context(None, &self.active.tx);
        if let Some(id) = &self.web.id {
            let list = self.inbox.messages(id);
            if list.is_empty() {
                let hint = ui::label(
                    if id.starts_with("plan-") {
                        "This local chat ended. Press Ctrl N to start a new chat. Personal ChatGPT history stays separate."
                    } else {
                        "Only the title is available locally. Connect to ChatGPT, open the original in your browser or import a chat export from •••."
                    },
                    "muted",
                );
                hint.set_wrap(true);
                hint.set_margin_top(12);
                self.ui.transcript.append(&hint);
            }
            let end = self.web.window_end.unwrap_or(list.len()).min(list.len());
            if end == list.len() {
                self.web.window_end = None;
            }
            let start = end.saturating_sub(self.web.window);
            self.ui.recall.web(&list[start..end]);
            for (index, m) in list[start..end].iter().enumerate() {
                let text = string(&m["text"]);
                if m["role"] == "user" {
                    let files: Vec<_> = items(&m["files"])
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    if files.is_empty() {
                        self.active.log.user(text);
                    } else {
                        self.active.log.user_with_files(text, &files);
                    }
                } else if m["role"] == "assistant" && !text.is_empty() {
                    self.active
                        .log
                        .item(&json!({"type":"agentMessage","text":text}));
                } else {
                    continue;
                }
                if let Some(row) = self.ui.transcript.last_child() {
                    row.set_widget_name(&format!("message-chatgpt-{}", start + index));
                }
            }
            if end < list.len() {
                let button = gtk::Button::with_label("Load newer messages  ↓");
                let tx = self.active.tx.clone();
                let serial = self.web.serial;
                button.connect_clicked(move |_| emit(&tx, Event::Chat(Input::Newer(serial))));
                self.ui.transcript.append(&button);
            }
        }
        if !keep {
            self.ui.bottom();
        }
    }
    pub fn web_send(&mut self) {
        let text = ui::content(&self.ui.prompt);
        if !self.is_chat_signed() || self.web.id.is_some() && !self.web.loaded {
            self.ui.message(
                "Connect to ChatGPT and sync first. Your draft is still here.",
                true,
            );
            return;
        }
        if self.native.uses_native() {
            if !self.native.using_plan() && !self.ui.attachments.is_empty() {
                self.ui.message(
                    "Native chat currently supports text only. Remove attachments first.",
                    true,
                )
            } else {
                self.native_send(text)
            }
            return;
        }
        if text.trim().is_empty() && !self.ui.attachments.is_empty() {
            self.ui
                .message("Add a message to send these files to ChatGPT.", false);
            return;
        }
        if !self.web.busy
            && !text.trim().is_empty()
            && self.web.pending.is_none()
            && self.ui.attachments.validate()
        {
            let uploads = match self.ui.attachments.uploads() {
                Ok(files) => files,
                Err(e) => {
                    self.ui.message(e, true);
                    return;
                }
            };
            self.ui.message("", false);
            self.web.submit(&text, uploads, &self.active.tx);
        }
    }
    pub fn web_reply(&mut self, n: u64, op: Action, mut r: Value) {
        if self.web.serial != n || self.web.pending != Some(op) {
            return;
        }
        self.web.pending = None;
        let was_busy = self.web.busy;
        self.web.busy = false;
        if let Action::Window(requested) = op {
            // A rejected switch can leave the original page intact. A failed
            // relaunch may instead return to a visible sign-in screen.
            if let Some(hidden) = r["hidden"].as_bool() {
                self.web.hidden = hidden;
                self.web.loaded = false;
                self.web.signed = false;
            }
            if r["ok"] == true && r["hidden"].as_bool() != Some(requested) {
                self.chat_input(Input::Disconnect);
                self.ui.message(
                    "Could not verify the ChatGPT window. Reconnect to continue.",
                    true,
                );
                return;
            }
        }
        if r["ok"] != true {
            if r["disconnected"] == true || op == Action::Connect {
                self.chat_input(Input::Disconnect);
            } else if op == Action::List {
                self.web.signed = false;
            } else if op == Action::Read || op == Action::Open {
                self.web.loaded = false;
            }
            self.ui.message(string(&r["error"]), true);
            return;
        }
        if op == Action::Offline {
            self.web.disconnect();
            self.tasks.refresh_chat_cache = true;
            self.ui.message(
                "Offline · Loaded chats stay in memory. Reconnect to send or refresh.",
                false,
            );
            return;
        }
        if op == Action::Connect {
            self.web.switchable = r["canHide"] == true;
            self.ui.message(
                "Sign in yourself in the temporary ChatGPT window, then click Sync chats.",
                false,
            );
            return;
        }
        if op == Action::Window(false) {
            self.web.run(Action::List, "", &self.active.tx);
            return;
        }
        if matches!(op, Action::List | Action::Window(true)) {
            self.web.signed = true;
            self.inbox.site = items(&r["rows"]).to_vec();
            self.render_list();
            self.ui.message("ChatGPT sidebar refreshed.", false);
            if self.web.id.is_some() {
                self.web.run(Action::Open, "", &self.active.tx);
            }
            return;
        }
        let id = string(&r["id"]).to_owned();
        if !inbox::valid_id(&id) || self.web.id.as_ref().is_some_and(|old| old != &id) {
            self.web.loaded = false;
            self.ui.message(
                "Different ChatGPT conversation. Reopen the intended chat.",
                true,
            );
            return;
        }
        let fresh = self.web.id.is_none();
        self.web.loaded = true;
        self.web.id = Some(id.clone());
        self.web.busy = r["busy"] == true;
        let old = self.inbox.live.get(&id);
        let stamp = if op == Action::Send {
            glib::DateTime::now_local()
                .map(|t| t.to_unix())
                .unwrap_or_default()
        } else {
            old.map(inbox::when).unwrap_or_default()
        };
        r["updatedAt"] = json!(stamp);
        if string(&r["name"]).is_empty() {
            r["name"] = json!(if fresh {
                ui::content(&self.ui.prompt)
            } else {
                self.ui.title.text().to_string()
            });
        }
        let changed = old.is_none_or(|v| v["messages"] != r["messages"]);
        let next = title(&r);
        let reindex = fresh || self.ui.title.text().as_str() != next || op == Action::Send;
        self.ui.title.set_text(&next);
        self.inbox.live.insert(id, r);
        if changed {
            self.ui.history_search.local_changed();
        }
        if op == Action::Open || op == Action::Send {
            self.web.window_end = None;
        }
        if fresh {
            self.ui.show_chat(true);
        }
        if op == Action::Send {
            self.ui.attachments.clear();
            self.ui.set_expanded(false);
            self.ui.prompt.buffer().set_text("");
            self.ui.prompt.grab_focus();
        }
        if changed || fresh || op == Action::Open {
            let adj = self.ui.history.vadjustment();
            let keep = op == Action::Read && adj.upper() - adj.page_size() - adj.value() > 80.;
            self.web_render(keep);
        }
        if !self.web.busy && (op == Action::Send || (op == Action::Read && was_busy)) {
            self.web_completed();
        } else if op == Action::Open {
            self.viewed();
        }
        if reindex || !self.web.busy {
            self.render_list();
        }
        if self.web.busy {
            let tx = self.active.tx.clone();
            glib::timeout_add_local_once(Duration::from_millis(850), move || {
                emit(&tx, Event::Chat(Input::Poll(n)))
            });
        }
    }
}
