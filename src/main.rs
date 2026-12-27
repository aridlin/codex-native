mod alerts;
mod app_icon;
mod receipts;
use alerts::Alert;
mod attachments;
mod browser;
mod budget;
mod catalog;
mod chat;
mod chat_export;
mod commands;
mod find;
mod flow;
mod icons;
mod inbox;
mod library;
mod management;
mod preferences;
mod press;
mod preview;
mod questions;
mod remote;
mod reviews;
mod scroll;
mod usage;
use reviews::{Action as Choice, Review};
mod server;
mod syntax;
mod transcript;
mod ui;
mod updates;
mod workspaces;
use futures_channel::mpsc::{self, UnboundedSender};
use futures_util::StreamExt;
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use server::Server;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use transcript::{Transcript, activity, items, string, title};
use ui::{Ui, content};

type Sender = UnboundedSender<Event>;
enum Event {
    Viewed,
    Chat(chat::Input),
    Web(u64, chat::Action, Value),
    Catalog(u64, Result<Vec<Value>, String>),
    Imported(u64, Result<Vec<Value>, String>),
    Preview(PathBuf),
    ChoosePreview,
    BlankCanvas,
    Canvas(String, String),
    ReadImage(String, String, u32, u64),
    UsageTick(bool),
    Manage(management::Action),
    Flow(flow::Action),
    Preferences,
    RemoteConflict,
    Answer(Value, Value),
    Reserve(Option<usage::Reserve>),
    BudgetSettings(u32, Option<usage::Reserve>, Option<u64>, u32),
    BudgetExpired(u64),
    Search,
    Automatic,
    BrowserToggle,
    BrowserDone(browser::Call, Value),
    Remote(remote::Action),
    Rpc(Value),
    Offline,
    New,
    Send,
    Action,
    Open(usize),
    Edit,
    Refresh,
    Model,
    Folder(PathBuf),
    More,
    Older,
    Close,
    Review(u64, Choice),
}
fn emit(tx: &Sender, e: Event) {
    let _ = tx.unbounded_send(e);
}
enum Request {
    Read(u64, String, String),
    Manage(management::Request),
    Flow(u64),
    Remote(remote::Request),
    Init,
    Compact,
    Account(u64),
    Usage(u64),
    Image(u64, String),
    Models,
    List(u64, bool),
    History(bool),
    Attach,
    Turn,
    Steer {
        thread: String,
        turn: String,
        retry: Option<Box<Review>>,
    },
    BudgetSteer(u64),
    Stop(String, String),
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Loading,
    Starting,
    Running,
    Stopping,
}
struct Client {
    ui: Ui,
    tx: Sender,
    server: Server,
    log: Transcript,
    serial: u64,
    pending: HashMap<u64, Request>,
    latest: u64,
    ready: bool,
    identity: Value,
    login: u64,
    index_serial: u64,
    importing: bool,
    inbox: inbox::Inbox,
    receipts: receipts::Receipts,
    web: chat::Web,
    chats: Vec<Value>,
    models: Vec<Value>,
    efforts: Vec<String>,
    cursor: Value,
    older: Value,
    path: String,
    automatic: bool,
    browser: browser::Browser,
    browser_registered: bool,
    browser_threads: HashSet<String>,
    reviews: reviews::Queue,
    retrying: Option<Review>,
    id: Option<String>,
    attached: bool,
    active_model: String,
    plan_sent: bool,
    compacting: bool,
    incoming: bool,
    turn: Option<String>,
    phase: Phase,
    flow: flow::State,
    prefs: preferences::Preferences,
    settings: budget::Settings,
    budget: budget::Budget,
    handoff: Option<u64>,
    staged: String,
    changes: HashMap<String, String>,
}
impl Client {
    fn new(ui: Ui, tx: Sender, server: Server) -> Self {
        let mut log = Transcript::new(ui.transcript.clone());
        log.context(None, &tx);
        let timer = tx.clone();
        let mut ticks = 0;
        glib::timeout_add_seconds_local(15, move || {
            if timer.is_closed() {
                return glib::ControlFlow::Break;
            }
            ticks = (ticks + 1) % 20;
            emit(&timer, Event::UsageTick(ticks == 0));
            glib::ControlFlow::Continue
        });
        let path = String::new();
        ui.project(&path);
        let prefs = preferences::Preferences::load();
        ui.review.set_selected(u32::from(prefs.manual));
        let mut c = Self {
            ui,
            prefs,
            receipts: receipts::Receipts::default(),
            flow: flow::State::default(),
            tx,
            server,
            log,
            serial: 0,
            pending: HashMap::new(),
            latest: 0,
            ready: false,
            identity: Value::Null,
            login: 0,
            index_serial: 0,
            importing: false,
            inbox: inbox::Inbox {
                limit: 40,
                ..Default::default()
            },
            web: chat::Web::default(),
            chats: vec![],
            models: vec![],
            efforts: vec![],
            cursor: Value::Null,
            older: Value::Null,
            path,
            automatic: true,
            browser: browser::Browser::default(),
            browser_registered: false,
            browser_threads: HashSet::new(),
            reviews: reviews::Queue::default(),
            retrying: None,
            id: None,
            attached: false,
            active_model: String::new(),
            plan_sent: false,
            compacting: false,
            incoming: false,
            turn: None,
            phase: Phase::Idle,
            settings: budget::Settings::load(),
            budget: budget::Budget::draft(),
            handoff: None,
            staged: String::new(),
            changes: HashMap::new(),
        };
        c.request(Request::Init, "initialize", server::hello());
        c.sync();
        c
    }
    fn request(&mut self, req: Request, method: &str, params: Value) {
        self.serial += 1;
        self.pending.insert(self.serial, req);
        self.server
            .send(json!({"method":method,"id":self.serial,"params":params}));
    }
    fn list(&mut self, more: bool) {
        self.latest += 1;
        let mut params = json!({"limit":40,"archived":self.inbox.archived,"currentAccountOnly":true,"modelProviders":[],"sortKey":"updated_at"});
        let query = self.ui.search.text().trim().to_owned();
        if self.inbox.query != query {
            self.inbox.reset_page(query.clone());
            self.inbox.codex.clear();
            self.cursor = Value::Null;
            self.render_list();
        }
        if !self.ready {
            return;
        }
        if more {
            params["cursor"] = self.cursor.clone();
        }
        if !query.trim().is_empty() {
            params["searchTerm"] = json!(query.trim());
        }
        self.ui.more.set_sensitive(false);
        self.request(Request::List(self.latest, more), "thread/list", params);
    }
    fn history(&mut self, more: bool) {
        if let Some(id) = &self.id {
            self.phase = Phase::Loading;
            self.ui.message("Loading messages…", false);
            self.request(
                Request::History(more),
                "thread/turns/list",
                server::history(id, &self.older),
            );
        }
    }
    fn sync(&self) {
        let idle = self.phase == Phase::Idle;
        let busy = self.phase == Phase::Running;
        let available = self.ready && idle;
        let u = &self.ui;
        let enabled = !self.web.active;
        let s = &self.settings;
        let b = &self.budget;
        u.usage.configure(s.display, b.reserve, enabled);
        u.workspaces
            .set_budget(s.mode, u.usage.meter(), b.limit, b.used, enabled, s.display);
        u.list.set_sensitive(idle);
        u.new.set_sensitive(idle);
        u.folder.set_sensitive(idle && self.id.is_none());
        u.unpin.set_visible(self.id.is_none() && !self.automatic);
        u.unpin.set_sensitive(idle);
        u.browser
            .set_sensitive(idle && (self.id.is_none() || self.browser_registered));
        u.older.set_sensitive(available);
        u.older.set_visible(!self.older.is_null());
        u.mode.set_sensitive(idle && !self.attached);
        u.review.set_sensitive(idle);
        u.plan.set_sensitive(idle);
        u.approvals
            .set_sensitive(self.ready && (idle || busy) && !self.incoming);
        u.attachments.set_sensitive(idle || busy);
        u.model.set_sensitive(available);
        u.effort
            .set_sensitive(available && !self.efforts.is_empty());
        u.prompt.set_editable(idle || busy);
        u.spinner.set_visible(!idle);

        u.send.set_sensitive(
            busy || (available
                && !self.blocked()
                && u.attachments.ready()
                && (!content(&u.prompt).trim().is_empty() || !u.attachments.is_empty())),
        );
        u.action.set_text(if busy { "■  STOP" } else { "▷  SEND" });
        u.send.set_tooltip_text(Some(if busy {
            "Stop turn"
        } else {
            "Send  ·  Enter     New line  ·  Shift+Enter"
        }));
        self.web_sync();
        self.flow_sync();
        self.management_sync();
    }
    fn reset(&mut self) {
        self.receipts.reset_view();
        self.web.clear();
        self.active_model.clear();
        self.plan_sent = false;
        self.compacting = false;
        self.ui.plan.set_active(false);
        self.ui.mode.set_selected(0);
        self.ui.questions.drain();
        self.budget = budget::Budget::draft();
        self.handoff = None;
        self.log.context(None, &self.tx);
        self.path.clear();
        self.automatic = true;
        self.ui.project("");
        self.browser.reset();
        self.browser_registered = false;
        self.pending
            .retain(|_, r| !matches!(r, Request::Steer { .. }));
        self.reviews.clear();
        self.retrying = None;
        self.draw_reviews();
        self.ui.browser.set_active(false);
        self.id = None;
        self.attached = false;
        self.turn = None;
        self.incoming = false;
        self.older = Value::Null;
        self.log.reset();
        self.ui.list.unselect_all();
        self.ui.show_chat(false);
        self.ui.title.set_text("New chat");
        self.ui.message("", false);
        self.ui.attachments.clear();
        self.ui.prompt.buffer().set_text("");
        self.ui.prompt.grab_focus();
    }
    fn model(&self) -> Option<&Value> {
        self.models
            .get((self.ui.model.selected() as usize).wrapping_sub(1))
    }
    fn efforts(&mut self) {
        self.efforts = self
            .model()
            .map(|m| {
                items(&m["supportedReasoningEfforts"])
                    .iter()
                    .filter_map(|v| v["reasoningEffort"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut names = vec!["Reasoning"];
        names.extend(self.efforts.iter().map(String::as_str));
        self.ui
            .effort
            .set_model(Some(&gtk::StringList::new(&names)));
        let key = self
            .model()
            .and_then(|m| m["model"].as_str())
            .unwrap_or_default();
        self.ui
            .effort
            .set_selected(self.prefs.effort_index(key, &self.efforts));
    }
    fn command(&mut self, cmd: commands::Command) -> bool {
        use commands::Command;
        let plan = matches!(cmd, Command::Plan(_));
        match cmd {
            Command::Plan(text) | Command::Default(text) => {
                self.ui.plan.set_active(plan);
                self.ui.prompt.buffer().set_text(&text);
                if !text.is_empty() {
                    return false;
                }
                self.ui.message(
                    if plan {
                        "Plan mode · describe the work to plan"
                    } else {
                        "Default mode"
                    },
                    false,
                );
            }
            Command::New => {
                if !self.ui.attachments.is_empty() {
                    self.ui.message(
                        "Remove the attached files before starting a new chat.",
                        true,
                    );
                } else {
                    self.reset();
                }
            }
            Command::Help => {
                self.ui.prompt.buffer().set_text("");
                commands::help(&self.ui.window);
            }
            Command::Compact => {
                self.ui.prompt.buffer().set_text("");
                if self.blocked() {
                    self.ui.message(self.budget_notice(), true);
                } else if self.attached && self.id.is_some() {
                    self.compacting = true;
                    self.phase = Phase::Starting;
                    self.ui.message("Compacting context…", false);
                    self.request(
                        Request::Compact,
                        "thread/compact/start",
                        json!({"threadId":self.id}),
                    );
                } else {
                    self.ui
                        .message("Send a message in this chat before compacting it.", true);
                }
            }
        }
        true
    }
    fn send(&mut self) {
        if self.web.active {
            self.web_send();
            return;
        }
        if !self.ready || self.phase != Phase::Idle {
            return;
        }
        if let Some(cmd) = commands::parse(&content(&self.ui.prompt))
            && self.command(cmd)
        {
            return;
        }
        if self.blocked() {
            self.ui.message(self.budget_notice(), true);
            return;
        }
        self.staged = content(&self.ui.prompt);
        if !self.ui.attachments.ready()
            || (self.staged.trim().is_empty() && self.ui.attachments.is_empty())
        {
            return;
        }
        if self.path.is_empty() && self.id.is_none() && self.automatic {
            match self.ui.workspaces.allocate() {
                Ok(path) => {
                    self.path = path.display().to_string();
                    self.ui.folder.set_tooltip_text(Some(&self.path));
                }
                Err(e) => {
                    self.ui.message(&e, true);
                    return;
                }
            }
        }
        if !std::path::Path::new(&self.path).is_dir() {
            self.ui.message("Project folder is unavailable.", true);
            return;
        }
        self.begin_turn();
    }
    fn begin_turn(&mut self) {
        self.phase = Phase::Starting;
        self.ui.message("Starting…", false);
        if !self.attached {
            let mut args = server::start(
                &self.path,
                self.id.as_deref(),
                self.ui.mode.selected() == 1,
                self.ui.reviewer(),
            );
            if self.id.is_none() && self.ui.browser.is_active() {
                args["dynamicTools"] = json!([browser::spec()]);
            }
            self.request(
                Request::Attach,
                if self.id.is_some() {
                    "thread/resume"
                } else {
                    "thread/start"
                },
                args,
            );
        } else {
            self.start_turn();
        }
    }
    fn start_turn(&mut self) {
        if self.blocked() {
            self.finish();
            return;
        }
        let model = self.model().and_then(|m| m["model"].as_str());
        let effort = self
            .efforts
            .get((self.ui.effort.selected() as usize).wrapping_sub(1))
            .map(String::as_str);
        let mut args = server::turn(
            self.id.as_deref().unwrap(),
            &self.staged,
            model,
            effort,
            self.ui.reviewer(),
        );
        let plan = self.ui.plan.is_active();
        if plan || self.plan_sent {
            let selected = model
                .filter(|s| !s.is_empty())
                .or_else(|| (!self.active_model.is_empty()).then_some(self.active_model.as_str()))
                .or_else(|| {
                    self.models
                        .iter()
                        .find(|m| m["isDefault"] == true)
                        .and_then(|m| m["model"].as_str())
                })
                .unwrap_or("");
            if !commands::plan_params(&mut args, selected, effort, plan) {
                self.finish();
                self.ui.message(
                    "Choose a model to change Plan mode. Your draft is still here.",
                    true,
                );
                return;
            }
        }
        if !self.flow_prepare(&mut args) {
            return;
        }
        if self.flow.launch.is_none() && self.retrying.is_none() {
            self.ui.attachments.append_to(&mut args);
        }
        self.request(Request::Turn, "turn/start", args);
    }
    fn running(&mut self, id: &str) {
        if self.phase != Phase::Starting || id.is_empty() {
            return;
        }
        self.turn = Some(id.into());
        self.phase = Phase::Running;
        self.ui.show_chat(true);
        self.log.context(Some(&self.path), &self.tx);
        self.log.turn(id);
        if self.compacting {
            self.ui.message("Compacting context…", false);
            return;
        }
        self.plan_sent = self.ui.plan.is_active();
        if let Some(model) = self.model().and_then(|m| m["model"].as_str()) {
            self.active_model = model.to_owned();
        }
        if self.flow_running() {
            // The queued input owns its files and must not clear the live draft.
        } else if let Some(review) = self.retrying.take() {
            self.reviews.grant(&review);
            // Keep any separately composed draft private during a retry.
            let files = review
                .call
                .as_ref()
                .and_then(|c| c.args["uploadPath"].as_str())
                .map(str::to_owned)
                .into_iter()
                .collect();
            self.browser.begin("", files);
            self.log.user(&self.staged);
        } else {
            if self.ui.browser.is_active() {
                self.browser
                    .begin(&self.staged, self.ui.attachments.paths());
            }
            self.log
                .user_with_files(&self.staged, &self.ui.attachments.labels());
            self.log
                .attached(self.ui.attachments.paths(), self.ui.attachments.pasted());
            self.ui.attachments.clear();
            self.ui.prompt.buffer().set_text("");
        }
        self.staged.clear();
        self.ui.message("Working…", false);
        self.ui.bottom();
        self.enforce();
    }
    fn finish(&mut self) {
        self.flow.finish();
        self.compacting = false;
        self.ui.questions.drain();
        self.handoff = None;
        self.turn = None;
        self.incoming = false;
        self.phase = Phase::Idle;
        self.changes.clear();
        self.browser.end();
        self.reviews.finish();
        if let Some(r) = self.retrying.take() {
            self.reviews.push(r, &self.tx);
        }
        self.draw_reviews();
        self.ui.message(
            if self.blocked() {
                self.budget_notice()
            } else {
                ""
            },
            false,
        );
        // An asynchronous finish must not pull the reader out of Find or search.
        if !gtk::prelude::GtkWindowExt::focus(&self.ui.window).is_some_and(|f| {
            f.is::<gtk::Entry>()
                || f.ancestor(gtk::Entry::static_type()).is_some()
                || f.ancestor(gtk::SearchEntry::static_type()).is_some()
                || f.is::<gtk::TextView>()
        }) {
            self.ui.prompt.grab_focus();
        }
    }
    fn blocked(&self) -> bool {
        if self.web.active {
            return false;
        }
        let mut meter = self.ui.usage.meter();
        meter.reserve = self.budget.reserve;
        self.budget.blocked() || meter.reached()
    }
    fn budget_notice(&self) -> &'static str {
        if self.budget.blocked() {
            budget::REACHED
        } else if self
            .budget
            .reserve
            .is_some_and(|r| self.ui.usage.meter().lookup(r.window).is_none())
        {
            "Waiting for account usage · refresh or clear the stopper"
        } else {
            "Stopper reached · drag it lower or to the bottom to clear"
        }
    }
    fn save_budget(&self) {
        if let Some(id) = &self.id
            && let Err(e) = self.budget.save(id)
        {
            self.ui
                .message(&format!("Chat budget only applied in memory · {e}"), true);
        }
    }
    fn limit(&mut self, limit: Option<u64>, reserve: Option<usage::Reserve>) {
        if self.budget.limit == limit && self.budget.reserve == reserve {
            return;
        }
        let blocked = self.blocked();
        self.budget.set(limit);
        self.budget.reserve = reserve;
        if !self.blocked() {
            self.handoff = None;
            if blocked {
                self.ui.message(
                    if self.phase == Phase::Idle {
                        "Chat budget updated"
                    } else {
                        "Budget updated · a stop already sent cannot be recalled."
                    },
                    false,
                );
            }
        }
        self.save_budget();
        self.enforce();
    }
    fn interrupt(&mut self) {
        if self.phase != Phase::Running {
            return;
        }
        let (Some(thread), Some(turn)) = (self.id.clone(), self.turn.clone()) else {
            return;
        };
        self.handoff = None;
        self.browser.reset();
        self.pending
            .retain(|_, r| !matches!(r, Request::Steer { .. } | Request::BudgetSteer(_)));
        self.reviews.clear();
        self.draw_reviews();
        self.ui.questions.drain();
        self.flow.pause();
        self.phase = Phase::Stopping;
        self.ui.message(
            if self.blocked() {
                "Chat budget reached · stopping…"
            } else {
                "Stopping…"
            },
            false,
        );
        self.request(
            Request::Stop(thread, turn),
            "turn/interrupt",
            json!({"threadId":self.id,"turnId":self.turn}),
        );
    }
    fn expire(&mut self, serial: u64) {
        if self.handoff == Some(serial) && self.blocked() {
            self.interrupt();
        }
    }
    fn usage_changed(&mut self, was_blocked: bool) {
        if was_blocked
            && !self.blocked()
            && self.phase == Phase::Idle
            && (self.ui.status.text().starts_with("Stopper reached")
                || self
                    .ui
                    .status
                    .text()
                    .starts_with("Waiting for account usage"))
        {
            self.ui.message("", false);
        }
        self.enforce();
    }
    fn enforce(&mut self) {
        if !self.blocked() || self.handoff.is_some() || self.incoming {
            return;
        }
        if self.phase != Phase::Running {
            if self.phase == Phase::Idle {
                self.ui.message(self.budget_notice(), false);
            }
            return;
        }
        Alert::Limit.send(&self.ui.window);
        let Some((secs, note)) = self.settings.handoff() else {
            return self.interrupt();
        };
        let (Some(thread), Some(turn)) = (&self.id, &self.turn) else {
            return;
        };
        let params = server::steer(thread, turn, note);
        // Release outstanding approval waits before asking for the handoff.
        for id in self.ui.questions.drain() {
            self.server
                .send(json!({"id":id,"result":questions::skip()}));
        }
        for mut r in self.reviews.take_pending() {
            self.answer(&mut r, false, false);
        }
        self.draw_reviews();
        let serial = self.serial + 1;
        self.handoff = Some(serial);
        self.request(Request::BudgetSteer(serial), "turn/steer", params);
        self.ui.message("Chat budget reached · wrapping up…", false);
        let tx = self.tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(secs), move || {
            emit(&tx, Event::BudgetExpired(serial))
        });
    }
    fn event(&mut self, e: Event) {
        match e {
            Event::Viewed => self.viewed(),
            Event::Chat(input) => self.chat_input(input),
            Event::Web(serial, op, data) => self.web_reply(serial, op, data),
            Event::ChoosePreview => self.choose_file(false),
            Event::Preview(path) => self.ui.preview.open(path),
            Event::Canvas(lang, text) => self.ui.preview.canvas(lang, text),
            Event::BlankCanvas => self.ui.preview.reopen(),
            Event::UsageTick(full) if full || self.budget.reserve.is_some() => self.usage_read(),
            Event::Manage(a) => self.manage(a),
            Event::Flow(a) => self.flow_action(a),
            Event::Preferences => self.preferences_changed(),
            Event::RemoteConflict => self.ui.remote.conflict(),
            Event::Answer(id, result)
                if self.phase == Phase::Running && self.ui.questions.resolve(&id) =>
            {
                self.ui.prompt.grab_focus();
                self.server.send(json!({"id":id,"result":result}));
                self.ui.message("Working…", false);
            }
            Event::Reserve(r) if !self.web.active => self.limit(self.budget.limit, r),
            Event::BudgetSettings(mode, reserve, limit, display) => {
                self.settings = budget::Settings { mode, display };
                if !self.web.active {
                    self.limit(limit, reserve);
                }
                self.ui
                    .usage
                    .configure(display, self.budget.reserve, !self.web.active);
                self.ui
                    .account
                    .set_tooltip_text(Some(&self.ui.usage.summary()));
                if let Err(e) = self.settings.save() {
                    self.ui
                        .message(&format!("Settings only applied in memory · {e}"), true);
                }
            }
            Event::BudgetExpired(serial) => self.expire(serial),
            Event::ReadImage(turn, item, index, token) => {
                if let Some(id) = self.id.clone().filter(|_| !self.web.active) {
                    self.request(
                        Request::Image(token, id.clone()),
                        "thread/images/read",
                        json!({"threadId":id,"turnId":turn,"itemId":item,"index":index}),
                    );
                }
            }
            Event::Catalog(serial, data) if self.index_serial == serial => {
                match data {
                    Ok(rows) => {
                        self.inbox.catalog = rows;
                        self.inbox.catalog_error.clear();
                    }
                    Err(error) => {
                        self.inbox.catalog.clear();
                        self.inbox.catalog_error = error;
                    }
                }
                self.render_list();
            }
            Event::Imported(login, data) => {
                self.importing = false;
                if login == self.login {
                    match data {
                        Ok(rows) => {
                            for mut r in rows {
                                let id = string(&r["id"]);
                                if inbox::valid_id(id) {
                                    let key = id.to_owned();
                                    if let Some(messages) = r["messages"].as_array_mut() {
                                        for m in messages {
                                            if let Some(t) =
                                                m["text"].as_str().filter(|t| t.contains('\0'))
                                            {
                                                m["text"] = json!(t.replace('\0', "�"));
                                            }
                                        }
                                    }
                                    self.inbox.imported.insert(key, r);
                                }
                            }
                            self.render_list();
                            if self.web.active && !self.web.loaded {
                                self.web_render(false);
                            }
                            self.ui.message(
                                &format!(
                                    "{} ChatGPT chats imported for this session.",
                                    self.inbox.imported.len()
                                ),
                                false,
                            );
                        }
                        Err(e) => self.ui.message(&e, true),
                    }
                }
            }
            Event::BrowserToggle => {
                if !self.ui.browser.is_active() {
                    self.browser.reset();
                }
                if self.phase == Phase::Idle {
                    self.ui.message(match (self.ui.browser.is_active(),self.ui.reviewer()){
                        (false,_)=>"",
                        (true,server::Reviewer::Automatic)=>"Browser on · Auto review covers routine steps. Sign in and finish checkout yourself.",
                        (true,server::Reviewer::Manual)=>"Browser on · You review navigation, clicks, typing and transfers.",
                    },false);
                }
            }
            Event::BrowserDone(call, reply) => {
                if self.phase != Phase::Running || self.turn.as_deref() != Some(&call.turn) {
                    return;
                }
                self.browser.done(&reply);
                let ok = reply["ok"] == true;
                let output = string(&reply["text"]);
                self.server.send(call.reply(ok, output));
                if !ok {
                    self.ui.message(output, true);
                }
            }
            Event::Remote(action) => {
                if let Some((req, method, args)) = self.ui.remote.action(action) {
                    self.request(Request::Remote(req), method, args);
                }
                return;
            }
            Event::Offline => {
                self.browser.reset();
                self.ui.remote.offline();
                self.ready = false;
                self.ui.usage.unavailable();
                self.ui.account.set_tooltip_text(None);
                self.index_serial += 1;
                self.finish();
                self.ui.account.set_text("Offline");
                self.ui
                    .message("Codex disconnected. Reopen this window to reconnect.", true);
            }
            Event::New
                if self.phase == Phase::Idle && self.web.pending != Some(chat::Action::Send) =>
            {
                self.reset()
            }
            Event::Send if self.phase == Phase::Running => self.flow_action(flow::Action::Steer),
            Event::Send => self.send(),
            Event::Action if self.phase == Phase::Running => self.interrupt(),
            Event::Action => self.send(),
            Event::Search => self.list(false),
            Event::Refresh => {
                self.list(false);
                self.usage_read();
                self.desktop_read();
                if self.web.started() && self.web.pending.is_none() && !self.web.busy {
                    self.web.run(chat::Action::List, "", &self.tx);
                }
            }
            Event::More => {
                self.inbox.limit += 40;
                if !self.cursor.is_null() {
                    self.list(true);
                } else {
                    self.render_list();
                }
            }
            Event::Older if self.phase == Phase::Idle && self.web.active => {
                self.ui.preserve_view();
                self.web.window += 32;
                self.web_render(true);
            }
            Event::Older if self.phase == Phase::Idle => self.history(true),
            Event::Model => {
                self.efforts();
                self.preferences_changed();
            }
            Event::Automatic if self.phase == Phase::Idle && self.id.is_none() => {
                self.path.clear();
                self.automatic = true;
                self.ui.project("");
            }
            Event::Folder(p) if self.phase == Phase::Idle && self.id.is_none() => {
                self.automatic = false;
                self.path = p.display().to_string();
                self.ui.project(&self.path);
            }
            Event::Open(index) if self.phase == Phase::Idle && index < self.chats.len() => {
                if self.archived_open(index) {
                    return;
                }
                let row = self.chats[index].clone();
                if !inbox::web(&row) && !self.ready {
                    self.ui
                        .message("Codex is offline. Reopen this window to reconnect.", true);
                    return;
                }
                self.reset();
                if inbox::web(&row) {
                    self.web_open(index, &row);
                    self.sync();
                    return;
                }
                self.set_product(false);
                let thread = string(&row["id"]);
                self.browser_registered = self.browser_threads.contains(thread);
                self.id = Some(thread.to_owned());
                self.receipts.opening(thread);
                self.budget = budget::Budget::open(thread);
                self.path = string(&row["cwd"]).into();
                let path = std::path::Path::new(&self.path);
                self.automatic = path.starts_with(self.ui.workspaces.root())
                    && path
                        .file_name()
                        .is_some_and(|s| s.to_string_lossy().starts_with("chat-"));
                self.ui
                    .list
                    .select_row(self.ui.list.row_at_index(index as i32).as_ref());
                self.ui.title.set_text(&title(&row));
                self.ui
                    .project(if self.automatic { "" } else { &self.path });
                self.ui.folder.set_tooltip_text(Some(&self.path));
                self.ui.show_chat(true);
                self.log.context(Some(&self.path), &self.tx);
                self.history(false);
            }
            Event::Review(serial, action) => {
                if let Some(mut review) = self.reviews.act(serial, action) {
                    if review.late {
                        if action == Choice::Allow {
                            self.retry(review);
                        }
                    } else if matches!(action, Choice::Expire | Choice::Defer) {
                        self.answer(&mut review, false, true);
                        review.late = true;
                        self.reviews.push(review, &self.tx);
                        if !self.incoming && self.phase == Phase::Running && !self.blocked() {
                            self.steer(None);
                        }
                    } else {
                        self.answer(&mut review, action == Choice::Allow, false);
                    }
                }
                self.draw_reviews();
            }
            Event::Rpc(v) => {
                if let Some(method) = v["method"].as_str() {
                    if !v["id"].is_null() {
                        self.approval(method, &v["id"], &v["params"]);
                    } else {
                        let before = self.phase;
                        self.notify(method, &v["params"]);
                        if before == self.phase {
                            return;
                        }
                    }
                } else if let Some(id) = v["id"].as_u64()
                    && let Some(req) = self.pending.remove(&id)
                {
                    self.response(req, &v);
                }
            }
            _ => {}
        }
        self.sync();
    }
    fn response(&mut self, req: Request, v: &Value) {
        match &req {
            Request::Read(n, id, rev) => {
                self.read_reply(*n, id, rev, &v["result"]);
                return;
            }
            Request::BudgetSteer(serial) => {
                if !v["error"].is_null() {
                    self.expire(*serial);
                }
                return;
            }
            Request::Stop(thread, turn)
                if self.id.as_ref() != Some(thread) || self.turn.as_ref() != Some(turn) =>
            {
                return;
            }
            Request::Image(token, thread) => {
                if self.id.as_ref() == Some(thread) {
                    self.log.image(*token, &v["result"]);
                }
                return;
            }
            Request::Account(n) | Request::Usage(n) if *n != self.login => return,
            Request::Usage(_) => {
                let data = &v["result"];
                if !data.is_null() {
                    let was_blocked = self.blocked();
                    self.ui.usage.snapshot(data);
                    self.usage_changed(was_blocked);
                    self.ui
                        .account
                        .set_tooltip_text(Some(&self.ui.usage.summary()));
                    if self.identity.is_object()
                        && data["accountId"].is_string()
                        && self.identity["accountId"] != data["accountId"]
                    {
                        self.identity["accountId"] = data["accountId"].clone();
                        self.desktop_read();
                    }
                }
                return;
            }
            _ => {}
        }
        if let Request::Manage(op) = req {
            self.managed(op, v);
            return;
        }
        if let Request::Flow(n) = req {
            self.flow_reply(n, v);
            return;
        }
        if let Request::Remote(op) = req {
            self.ui.remote.response(op, v);
            return;
        }
        if let Request::Steer {
            thread,
            turn,
            retry,
        } = req
        {
            if self.id.as_ref() != Some(&thread) {
                return;
            }
            if let Some(r) = retry {
                if v["error"].is_null() {
                    if self.turn.as_ref() == Some(&turn) {
                        self.reviews.grant(&r);
                    }
                    self.log.user(&r.notice());
                } else if self.phase == Phase::Idle && self.turn.is_none() {
                    // The initial turn completed while steering was in flight.
                    self.retry(*r);
                } else {
                    self.reviews.push(*r, &self.tx);
                    self.ui
                        .message("Could not steer the turn. Approval kept for review.", true);
                }
                self.draw_reviews();
            }
            return;
        }
        if matches!(req,Request::List(seq,_) if seq!=self.latest) {
            return;
        }
        if let Some(error) = v["error"]["message"].as_str() {
            match req {
                Request::Init => self.ui.account.set_text("Offline"),
                Request::Models | Request::Account(_) => return,
                Request::List(..) => {
                    self.render_list();
                    self.ui.message(error, true);
                    return;
                }
                Request::Stop(..) if self.turn.is_some() => self.phase = Phase::Running,
                Request::History(false) => {
                    self.receipts.reset_view();
                    self.finish();
                }
                _ => self.finish(),
            }
            self.ui.message(error, true);
            return;
        }
        let r = &v["result"];
        match req {
            Request::Read(..)
            | Request::Manage(_)
            | Request::Flow(_)
            | Request::Remote(_)
            | Request::Usage(_)
            | Request::Image(..)
            | Request::Steer { .. } => {
                unreachable!()
            }
            Request::Init => {
                self.ready = true;
                self.server
                    .send(json!({"method":"initialized","params":{}}));
                self.account_read();
                self.list(false);
                self.request(Request::Models, "model/list", json!({}));
            }
            Request::Account(_) => {
                self.ui.remote.account(r);
                self.ui.usage.plan(string(&r["account"]["planType"]));
                self.identity = json!({"account":{"type":r["account"]["type"]},"userId":r["userId"],"workspaceRouting":{"chatgptAccountId":r["workspaceRouting"]["chatgptAccountId"]}});
                self.desktop_read();
                self.usage_read();
                let name = match string(&r["account"]["type"]) {
                    "chatgpt" => "ChatGPT",
                    "apiKey" => "API key",
                    "" if r["requiresOpenaiAuth"] == true => "Run codex login",
                    _ => "Local Codex",
                };
                self.ui.account.set_text(name);
            }
            Request::Models => {
                self.models = items(&r["data"])
                    .iter()
                    .filter(|m| m["hidden"] != true)
                    .cloned()
                    .collect();
                let mut names = vec!["Default model"];
                names.extend(
                    self.models
                        .iter()
                        .map(|m| m["displayName"].as_str().unwrap_or(string(&m["model"]))),
                );
                self.ui.model.set_model(Some(&gtk::StringList::new(&names)));
                let choice = self.prefs.model_index(&self.models);
                self.ui.model.set_selected(choice);
                self.efforts();
            }
            Request::List(_, more) => {
                if !more {
                    self.inbox.codex.clear();
                }
                self.receipts.page(r);
                self.inbox.codex.extend_from_slice(items(&r["data"]));
                self.cursor = r["nextCursor"].clone();
                self.render_list();
                self.viewed();
            }
            Request::History(more) => {
                if items(&r["data"])
                    .iter()
                    .flat_map(|t| items(&t["items"]))
                    .any(|i| i["type"] == "dynamicToolCall" && i["tool"] == "native_browser")
                {
                    self.browser_registered = true;
                }
                if more {
                    if !items(&r["data"]).is_empty() {
                        self.ui.preserve_view();
                        self.log.prepend(items(&r["data"]));
                    }
                } else {
                    for turn in items(&r["data"]).iter().rev() {
                        self.log.turn(string(&turn["id"]));
                        for item in items(&turn["items"]) {
                            self.log.item(item);
                        }
                    }
                    self.ui.bottom();
                }
                self.older = r["nextCursor"].clone();
                self.finish();
                self.viewed();
            }
            Request::Attach => {
                if let Err(msg) =
                    server::check_session(r, self.ui.mode.selected() == 1, self.ui.reviewer())
                {
                    self.finish();
                    self.ui.message(msg, true);
                    return;
                }
                let Some(id) = r["thread"]["id"].as_str() else {
                    self.finish();
                    self.ui.message("Missing thread ID", true);
                    return;
                };
                if self.id.is_none() {
                    self.browser_registered = self.ui.browser.is_active();
                    let title = if self.staged.trim().is_empty() {
                        self.ui
                            .attachments
                            .labels()
                            .into_iter()
                            .next()
                            .unwrap_or_else(|| "New chat".into())
                    } else {
                        self.staged
                            .trim()
                            .lines()
                            .next()
                            .unwrap_or("New chat")
                            .chars()
                            .take(80)
                            .collect()
                    };
                    self.ui.title.set_text(&title);
                }
                if self.browser_registered {
                    self.browser_threads.insert(id.to_owned());
                }
                if self.id.as_deref().is_some_and(|existing| existing != id) {
                    self.finish();
                    self.ui
                        .message("Codex resumed a different chat. Nothing sent.", true);
                    return;
                }
                self.active_model = string(&r["model"]).into();
                self.plan_sent = r["collaborationMode"]["mode"] == "plan";
                let new_chat = self.id.is_none();
                self.id = Some(id.to_owned());
                if new_chat && (self.budget.limit.is_some() || self.budget.reserve.is_some()) {
                    self.save_budget();
                }
                self.attached = true;
                self.start_turn();
            }
            Request::Turn => self.running(string(&r["turn"]["id"])),
            Request::Compact => {}
            Request::Stop(..) => {}
            Request::BudgetSteer(_) => unreachable!(),
        }
    }
    fn notify(&mut self, m: &str, p: &Value) {
        if m == "account/rateLimits/updated" {
            let was_blocked = self.blocked();
            self.ui.usage.update(p);
            self.usage_changed(was_blocked);
            self.sync();
            self.ui
                .account
                .set_tooltip_text(Some(&self.ui.usage.summary()));
            return;
        }
        if m == "account/updated" {
            self.index_serial += 1;
            self.identity = Value::Null;
            self.inbox = crate::inbox::Inbox {
                limit: 40,
                ..Default::default()
            };
            self.receipts = Default::default();
            self.ui.remote.account(&Value::Null);
            self.reset_management();
            self.flow = flow::State::default();
            self.web.disconnect();
            if self.phase == Phase::Idle {
                self.reset();
            }
            self.ui.usage.unavailable();
            self.ui.account.set_tooltip_text(None);
            self.render_list();
            self.account_read();
            self.list(false);
            self.sync();
            return;
        }
        if m == "thread/readState/changed" {
            let id = string(&p["threadId"]);
            self.receipts.update(id, &p["readState"]);
            self.repaint_receipt(false, id);
            self.viewed();
            return;
        }
        if m == "remoteControl/status/changed" {
            self.ui.remote.status(p);
            return;
        }
        if m == "turn/completed" && self.id.as_deref() != p["threadId"].as_str() {
            self.completed(p, false);
            self.list(false);
            return;
        }
        if self.ui.remote.connected() && m == "thread/started" {
            self.list(false);
            return;
        }
        if m == "serverRequest/resolved" {
            self.ui.questions.resolve(&p["requestId"]);
            self.reviews.resolve(&p["requestId"]);
            self.draw_reviews();
            return;
        }
        if self.id.is_none() || self.id.as_deref() != p["threadId"].as_str() {
            return;
        }
        if m == "turn/started" {
            let id = string(&p["turn"]["id"]);
            // Phone-originated turns must not consume the local draft.
            if self.phase == Phase::Idle && self.ui.remote.connected() && !id.is_empty() {
                self.log.turn(id);
                self.incoming = true;
                self.turn = Some(id.into());
                self.phase = Phase::Running;
                self.ui.message("Working remotely…", false);
            } else {
                self.running(id);
            }
            return;
        }
        if m == "thread/settings/updated" && self.ui.remote.connected() {
            let settings = &p["threadSettings"];
            let sandbox = if self.ui.mode.selected() == 1 {
                "workspaceWrite"
            } else {
                "readOnly"
            };
            if settings["sandboxPolicy"]["type"] != sandbox
                || settings["approvalsReviewer"] != self.ui.reviewer().wire()
                || settings["approvalPolicy"] != "on-request"
                || settings["cwd"] != self.path
            {
                self.attached = false;
            }
            return;
        }
        if m == "thread/name/updated" {
            if let Some(name) = p["threadName"].as_str() {
                self.ui.title.set_text(name);
            }
            return;
        }
        let Some(turn) = &self.turn else {
            return;
        };
        if let Some(other) = p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str())
            && other != turn
        {
            return;
        }
        if m == "thread/tokenUsage/updated" {
            if p["turnId"].as_str() == Some(turn) && self.budget.observe(&p["tokenUsage"]) {
                self.save_budget();
                self.enforce();
                self.sync();
            }
            return;
        }

        let i = &p["item"];
        match m {
            "item/agentMessage/delta" | "item/plan/delta" => {
                self.log.delta(string(&p["itemId"]), string(&p["delta"]))
            }
            "item/started" => {
                let text = activity(i);
                if i["type"] == "fileChange" {
                    let patch = items(&i["changes"])
                        .iter()
                        .map(|f| format!("{}\n{}", string(&f["path"]), string(&f["diff"])))
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    self.changes.insert(string(&i["id"]).into(), patch);
                }
                if !text.is_empty() {
                    self.ui.message(&text, false);
                }
            }
            "item/completed" => {
                if !matches!(string(&i["type"]), "userMessage" | "steeringUserMessage")
                    || self.incoming
                {
                    self.log.item(i);
                }
                self.ui.message("Working…", false);
            }
            "item/autoApprovalReview/started" => {
                self.ui.message("Codex is reviewing a request…", false)
            }
            "item/autoApprovalReview/completed" => {
                let status = string(&p["review"]["status"]);
                self.ui
                    .message(&format!("Auto review · {status}"), status != "approved");
            }
            "turn/completed" => {
                self.completed(p, true);
                self.flow_complete(p);
                if let Some(err) = p["turn"]["error"]["message"].as_str() {
                    self.ui.message(err, true);
                } else if !self.blocked() && p["turn"]["status"] == "interrupted" {
                    self.ui.message("Stopped", false);
                }
                self.list(false);
            }
            "error" => self.ui.message(string(&p["error"]["message"]), true),
            _ => return,
        }
        if self.handoff.is_some() && self.phase == Phase::Running {
            self.ui.message("Chat budget reached · wrapping up…", false);
        }
    }
    fn approval(&mut self, m: &str, id: &Value, p: &Value) {
        let active = self.id.is_some()
            && self.id.as_deref() == p["threadId"].as_str()
            && self.turn.as_deref() == p["turnId"].as_str()
            && self.turn.is_some();
        // The mobile client may own a different thread. Do not send a
        // competing decision on its behalf.
        if !active && self.ui.remote.connected() {
            return;
        }
        if m == "item/tool/requestUserInput" {
            if !active
                || self.phase != Phase::Running
                || self.handoff.is_some()
                || !self.ui.questions.ask(id, p)
            {
                self.server
                    .send(json!({"id":id,"result":questions::skip()}));
            } else {
                Alert::Question.send(&self.ui.window);
            }
            return;
        }
        if m == "item/tool/call" && p["tool"] == "native_browser" {
            let mut call = browser::Call::from(id, p);
            if !active
                || !self.ui.browser.is_active()
                || !self.browser_registered
                || self.phase != Phase::Running
            {
                self.server.send(call.reply(
                    false,
                    "Browser is off. Enable the globe in a new chat before sending.",
                ));
                return;
            }
            if self.reviews.has_browser() {
                self.server
                    .send(call.reply(false, "Wait for the pending browser decision."));
                return;
            }
            let reviewer = if self.incoming {
                server::Reviewer::Manual
            } else {
                self.ui.reviewer()
            };
            match self.browser.review(&mut call.args, reviewer) {
                Ok(Some(detail)) => {
                    let key = json!({"browser":call.args,"host":self.browser.context(),"target":detail,"thread":self.id});
                    let mut r =
                        Review::new(id, key, "Browser action", detail, Value::Null, Value::Null);
                    r.call = Some(call);
                    self.offer(r);
                }
                Ok(None) => self.browser.submit(call, &self.tx),
                Err(message) => self.server.send(call.reply(false, message)),
            }
            return;
        }
        let reason = string(&p["reason"]);
        let net = &p["networkApprovalContext"];
        let network = net["host"]
            .as_str()
            .filter(|h| !h.trim().is_empty())
            .map(|host| format!("\nNetwork  {}  {host}", string(&net["protocol"])));
        let (heading, details, yes, no) = match m {
            "item/commandExecution/requestApproval" => (
                match string(&p["kind"]) {
                    "humanCommand" => "Human approval required",
                    "writeStdin" => "Allow terminal input?",
                    _ if network.is_some() => "Allow network access?",
                    _ => "Allow command?",
                },
                format!(
                    "{}\n{}\n\n{}{}",
                    string(&p["cwd"]),
                    reason,
                    string(&p["command"]),
                    network.as_deref().unwrap_or_default()
                ),
                p["command"]
                    .as_str()
                    .or(network.as_deref())
                    .filter(|s| !s.is_empty())
                    .map(|_| json!({"decision":"accept"})),
                json!({"decision":"decline"}),
            ),
            "item/fileChange/requestApproval" => {
                let paths = self.changes.get(string(&p["itemId"]));
                (
                    "Allow file changes?",
                    format!(
                        "{}\n{}\n{}",
                        reason,
                        paths.cloned().unwrap_or_default(),
                        string(&p["grantRoot"])
                    ),
                    paths
                        .filter(|s| !s.trim().is_empty())
                        .map(|_| json!({"decision":"accept"})),
                    json!({"decision":"decline"}),
                )
            }
            "item/permissions/requestApproval" => (
                "Grant permissions for this turn?",
                format!(
                    "{}\n{}",
                    reason,
                    serde_json::to_string_pretty(&p["permissions"]).unwrap_or_default()
                ),
                Some(json!({"permissions":p["permissions"],"scope":"turn"})),
                json!({"permissions":{},"scope":"turn"}),
            ),
            _ => {
                self.server.send(json!({"id":id,"error":{"code":-32601,"message":"Unsupported native client request"}}));
                return;
            }
        };
        if !active || self.phase != Phase::Running || yes.is_none() {
            self.server.send(json!({"id":id,"result":no}));
            return;
        }
        let key = reviews::key(m, p, self.changes.get(string(&p["itemId"])));
        let mut r = Review::new(id, key, heading, details, yes.unwrap(), no);
        r.reference = string(&p["itemId"]).to_owned();
        self.offer(r);
    }
    fn draw_reviews(&self) {
        // GTK must release the focused button before its ancestors are removed.
        if self.ui.approvals.focus_child().is_some() {
            self.ui.prompt.grab_focus();
        }
        self.reviews.render(&self.ui.approvals, &self.tx);
    }
    fn offer(&mut self, mut review: Review) {
        if self.blocked() && !self.incoming {
            self.answer(&mut review, false, false);
        } else if !self.incoming && self.reviews.consume(&review) {
            self.answer(&mut review, true, false);
        } else if self.reviews.deferred(&review) {
            self.answer(&mut review, false, true);
        } else {
            Alert::Approval.send(&self.ui.window);
            self.reviews.push(review, &self.tx);
            self.draw_reviews();
        }
    }
    fn answer(&mut self, r: &mut Review, allow: bool, delayed: bool) {
        let allow = allow && self.phase == Phase::Running;
        if r.call.is_some() {
            if allow {
                if let Some(call) = r.call.take() {
                    self.browser.submit(call, &self.tx);
                }
            } else if let Some(call) = &r.call {
                let reason = if delayed {
                    "No decision yet. Skip this action and continue independent work. Wait for explicit approval before retrying."
                } else {
                    "User declined this browser action. Do not retry."
                };
                self.server.send(call.reply(false, reason));
            }
        } else {
            let result = if allow { &r.yes } else { &r.no };
            self.server.send(json!({"id":r.id,"result":result}));
        }
    }
    fn steer(&mut self, retry: Option<Box<Review>>) {
        let (Some(thread), Some(turn)) = (self.id.clone(), self.turn.clone()) else {
            return;
        };
        let text=retry.as_ref().map(|r|r.notice()).unwrap_or_else(||"The previous request is still awaiting a decision. Skip it for now and continue any independent work. Do not retry it without explicit approval.".to_owned());
        let params = server::steer(&thread, &turn, &text);
        self.request(
            Request::Steer {
                thread,
                turn,
                retry,
            },
            "turn/steer",
            params,
        );
    }
    fn retry(&mut self, r: Review) {
        if self.blocked() {
            self.reviews.push(r, &self.tx);
            self.ui.message(self.budget_notice(), true);
            return;
        }
        if self.incoming
            || !self.ready
            || !self.attached
            || self.id.is_none()
            || (r.call.is_some() && !self.ui.browser.is_active())
        {
            self.reviews.push(r, &self.tx);
            self.ui.message(
                "Retry needs the original chat, permissions and tools.",
                true,
            );
        } else if self.phase == Phase::Running {
            self.steer(Some(Box::new(r)));
        } else if self.phase == Phase::Idle {
            self.staged = r.notice();
            self.retrying = Some(r);
            self.phase = Phase::Starting;
            self.ui.message("Resuming with your approval…", false);
            self.start_turn();
        } else {
            self.reviews.push(r, &self.tx);
        }
    }
}
fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("io.github.aridlin.CodexNative")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        let (tx, mut rx) = mpsc::unbounded();
        let ui = Ui::new(app, &tx);
        app_icon::mount(&ui.window);
        ui.window.present();
        updates::start(&ui.window);
        ui.prompt.grab_focus();
        let close = tx.clone();
        ui.window.connect_destroy(move |_| {
            emit(&close, Event::Close);
        });
        match Server::spawn(tx.clone()) {
            Ok(server) => {
                let mut c = Client::new(ui, tx, server);
                glib::MainContext::default().spawn_local(async move {
                    let mut last_frame = std::time::Instant::now();
                    while let Some(e) = rx.next().await {
                        if matches!(e, Event::Close) {
                            break;
                        }
                        c.event(e);
                        if last_frame.elapsed() >= std::time::Duration::from_millis(6) {
                            glib::timeout_future(std::time::Duration::from_millis(1)).await;
                            last_frame = std::time::Instant::now();
                        }
                    }
                });
            }
            Err(e) => {
                ui.message(&format!("Could not start Codex. {e}"), true);
                ui.account.set_text("Offline");
            }
        }
    });
    app.run()
}
