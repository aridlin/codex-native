mod access;
mod actions;
mod activity;
mod agents;
mod alerts;
mod app_icon;
mod board;
mod bookmarks;
mod changes;
mod chat_memory;
mod code_review;
mod console;
mod dictation;
mod drafts;
mod elicitation;
mod explorer;
mod export;
mod goal;
mod history_search;
mod modal;
mod palette;
mod patch;
mod pins;
mod plans;
mod prompts;
mod recall;
mod receipts;
mod skill_manager;
mod stats;
mod status;
mod suggestions;
mod tabs;
mod task_menu;
mod tasks;
mod terminals;
mod text_size;
mod tool_log;
mod tools;
mod turn_view;
use alerts::Alert;
mod attachments;
mod browser;
mod budget;
mod catalog;
mod chat;
mod chat_export;
mod commands;
mod companion;
mod connection;
mod file_lock;
mod find;
mod flow;
mod icons;
mod inbox;
mod library;
mod management;
mod model_picker;
mod preferences;
mod press;
mod preview;
mod progress;
mod questions;
mod remote;
mod reviews;
mod scroll;
mod sections;
mod usage;
use reviews::{Action as Choice, Review};
mod server;
mod sign_in;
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
use transcript::{Transcript, activity, items, string};
use ui::{Ui, content};

#[derive(Clone)]
struct Sender {
    channel: UnboundedSender<Event>,
    page: u64,
}
impl Sender {
    fn for_page(&self, page: u64) -> Self {
        Self {
            channel: self.channel.clone(),
            page,
        }
    }
    fn is_closed(&self) -> bool {
        self.channel.is_closed()
    }
}
enum Event {
    Companion(companion::Action),
    PlanRestored(Box<chat::native::Reply>),
    Tab(tabs::Action),
    From(u64, Box<Event>),
    Reveal(bool, String),
    Cycle(bool),
    Travel(bool),
    Viewed,
    Chat(chat::Input),
    Web(u64, chat::Action, Value),
    NativeList(u64, u32, Result<native_chat::Page, native_chat::Error>),
    Catalog(u64, Result<Vec<Value>, String>),
    Imported(u64, Result<Vec<Value>, String>),
    Preview(PathBuf),
    PreviewImage(String, std::sync::Arc<[u8]>),
    Board(board::Action),
    Jump,
    Bookmarks(Option<bookmarks::Mark>),
    OpenBookmark(u64, bookmarks::Key),
    Quote(String),
    SavedPrompts,
    Dictate,
    Access(bool),
    AccessTimeout(u64),
    QueueCheckTimeout(u64),
    Approvals,
    InsertPrompt(prompts::Insert),
    ReviewComment(patch::Insert),
    PreviewLine(PathBuf, u32),
    CodeReview(code_review::Action),
    Diff(String),
    UsePlan(String),
    ShowPlan,
    RemovePlan,
    ChoosePreview,
    Explore,
    Goal(goal::Action),
    Agents(agents::Action),
    Changes,
    Worktrees,
    UseWorktree(changes::Target),
    Memory(chat_memory::Action),
    Terminals(terminals::Action),
    Tools(tools::Action),
    Skills(skill_manager::Action),
    Console(console::Action),
    ShowExport,
    ChatFiles,
    Sections(sections::Action),
    Export(export::Action),
    AttachWorkspace(explorer::Request),
    HistorySearch,
    HistoryHit(String, String),
    Suggest(u64),
    BlankCanvas,
    Canvas(String, String),
    ReadImage(String, String, u32, u64),
    UsageTick(bool),
    UsageTimeout(u64),
    RemoteTimeout(u64),
    Stats(stats::Action),
    Manage(management::Action),
    Select(management::batch::Action),
    Flow(flow::Action),
    Preferences,
    RemoteConflict(u64),
    Reconnect,
    ConnectTimeout(u64),
    Reload,
    Acknowledge,
    FocusAnswer,
    Drafts,
    Activity,
    Progress,
    Actions,
    OpenAlert(u64),
    RestoreDraft(drafts::Target),
    Recover(u64, drafts::Action),
    Autosave,
    RememberChat(u64, bool),
    Answer(Value, Value),
    Reserve(Option<usage::Reserve>),
    BudgetSettings(u64, u32, Option<usage::Reserve>, Option<u64>, u32),
    BudgetExpired(u64),
    Filter(inbox::Filter),
    Search,
    Automatic,
    BrowserToggle,
    BrowserDone(browser::Call, Value),
    Remote(remote::Action),
    SignIn(sign_in::Action),
    Adjust(model_picker::Action),
    Rpc(u64, Value),
    Offline(u64),
    New,
    ExpandDraft,
    Send,
    RunCommand(&'static str),
    Action,
    Open(String),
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
    let local = matches!(
        e,
        Event::Edit
            | Event::Approvals
            | Event::Progress
            | Event::ExpandDraft
            | Event::Suggest(_)
            | Event::Goal(_)
            | Event::Agents(_)
            | Event::Memory(_)
            | Event::Changes
            | Event::Worktrees
            | Event::UseWorktree(_)
            | Event::Terminals(_)
            | Event::Tools(_)
            | Event::Skills(_)
            | Event::CodeReview(_)
            | Event::AttachWorkspace(_)
            | Event::ShowPlan
            | Event::RemovePlan
            | Event::UsePlan(_)
            | Event::Quote(_)
            | Event::Diff(_)
            | Event::Action
            | Event::Answer(..)
            | Event::Review(..)
            | Event::BrowserDone(..)
            | Event::ReadImage(..)
            | Event::PreviewImage(..)
            | Event::BudgetExpired(_)
            | Event::Flow(_)
            | Event::Model
            | Event::Access(_)
            | Event::AccessTimeout(_)
            | Event::QueueCheckTimeout(_)
            | Event::Dictate
            | Event::Adjust(_)
            | Event::Preferences
            | Event::Folder(_)
            | Event::Automatic
            | Event::BrowserToggle
            | Event::Older
            | Event::Send
            | Event::RunCommand(_)
            | Event::FocusAnswer
            | Event::Viewed
            | Event::Web(..)
            | Event::Chat(_)
    );
    let _ = tx.channel.unbounded_send(if local && tx.page != 0 {
        Event::From(tx.page, Box::new(e))
    } else {
        e
    });
}
enum Request {
    Access(access::Request),
    Goal(goal::Op),
    Agents(agents::Request),
    Memory(chat_memory::Request),
    Terminals(terminals::Request),
    Tools(tools::Request),
    Skills(skill_manager::Request),
    Console(console::Request),
    Export(export::Request),
    Sections(sections::Request),
    ConfigureReview,
    StartReview,
    Pins(u64, u64),
    Locate(u64, String, u64, Option<String>),
    Visit(tasks::Lookup),
    OpenBookmark(u64, u64, bookmarks::Key),
    Read(receipts::Mark),
    Manage(management::Request),
    Batch(management::batch::Request),
    Flow(u64),
    ServerQueue(flow::server_queue::Request),
    QueueCheck(u64, Value),
    ReopenTab(u64, u64, u64),
    Remote(remote::Request),
    SignIn(sign_in::Request),
    Adjust(model_picker::Change),
    Init,
    Compact,
    Account(u64),
    Usage(u64),
    Stats(stats::Query),
    Image(u64, String),
    Models,
    List(u64, bool),
    History(bool),
    Reload,
    HistorySearch(u64),
    Suggest(u64),
    Attach,
    PreparePlan(String),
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
struct Conversation {
    phone_id: String,
    phone_delivery: companion::Delivery,
    access: access::State,
    interrupted: bool,
    goal: goal::State,
    git_changes: changes::State,
    agents: agents::State,
    memory: chat_memory::State,
    terminals: terminals::State,
    tools: tools::State,
    skills: skill_manager::State,
    code_review: Option<code_review::Job>,
    review_roots: HashSet<String>,
    tx: Sender,
    log: Transcript,
    receipts: receipts::Receipts,
    composer: preferences::Preferences,
    efforts: Vec<String>,
    picker: model_picker::State,
    older: Value,
    path: String,
    automatic: bool,
    browser: browser::Browser,
    browser_registered: bool,
    reviews: reviews::Queue,
    retrying: Option<Review>,
    id: Option<String>,
    attached: bool,
    active_model: String,
    plan_sent: bool,
    proposal: Option<String>,
    compacting: bool,
    incoming: bool,
    turn: Option<String>,
    phase: Phase,
    flow: flow::State,
    budget: budget::Budget,
    tokens: Value,
    handoff: Option<u64>,
    staged: String,
    changes: HashMap<String, Value>,
}
impl Conversation {
    fn new(
        page: &ui::Page,
        tx: Sender,
        receipts: receipts::Receipts,
        bookmarks: bookmarks::Index,
        composer: preferences::Preferences,
    ) -> Self {
        let mut log = Transcript::new(page.transcript.clone(), bookmarks);
        log.context(None, &tx);
        let path = String::new();
        Self {
            phone_id: glib::uuid_string_random().to_string(),
            phone_delivery: Default::default(),
            access: Default::default(),
            interrupted: false,
            goal: goal::State::default(),
            git_changes: Default::default(),
            agents: Default::default(),
            memory: Default::default(),
            terminals: Default::default(),
            tools: Default::default(),
            skills: Default::default(),
            code_review: None,
            review_roots: HashSet::new(),
            receipts,
            flow: flow::State::default(),
            tx,
            log,
            composer,
            efforts: vec![],
            older: Value::Null,
            path,
            automatic: true,
            browser: browser::Browser::default(),
            browser_registered: false,
            reviews: reviews::Queue::default(),
            retrying: None,
            id: None,
            attached: false,
            active_model: String::new(),
            picker: Default::default(),
            plan_sent: false,
            proposal: None,
            compacting: false,
            incoming: false,
            turn: None,
            phase: Phase::Idle,
            budget: budget::Budget::draft(),
            tokens: Value::Null,
            handoff: None,
            staged: String::new(),
            changes: HashMap::new(),
        }
    }
}
struct Client {
    active: Conversation,
    tasks: tasks::Tasks,
    board: board::State,
    stats: stats::State,
    console: console::State,
    drafts: drafts::Drafts,
    recovery: drafts::Recovery,
    prompts: prompts::Library,
    bookmarks: bookmarks::Index,
    export: export::State,
    sections: sections::State,
    batch: management::batch::State,
    decisions: reviews::Decisions,
    foreground: bool,
    popout: bool,
    ui: Ui,
    server: Server,
    serial: u64,
    pending: HashMap<u64, Request>,
    latest: u64,
    ready: bool,
    children: agents::Children,
    identity: Value,
    login: u64,
    index_serial: u64,
    importing: bool,
    inbox: inbox::Inbox,
    web: chat::Web,
    native: chat::native::Account,
    chats: Vec<Value>,
    models: Vec<Value>,
    cursor: Value,
    browser_threads: HashSet<String>,
    prefs: preferences::Preferences,
    settings: budget::Settings,
}
impl Client {
    fn new(ui: Ui, tx: Sender) -> Self {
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
        ui.set_choice(&ui.review, None, u32::from(prefs.manual));
        let bookmarks = bookmarks::Index::default();
        let mut c = Self {
            active: Conversation::new(
                &ui.page,
                tx.for_page(1),
                Default::default(),
                bookmarks.clone(),
                prefs.clone(),
            ),
            bookmarks,
            foreground: true,
            popout: false,
            drafts: Default::default(),
            recovery: Default::default(),
            prompts: Default::default(),
            export: Default::default(),
            sections: Default::default(),
            batch: Default::default(),
            decisions: Default::default(),
            tasks: Default::default(),
            board: Default::default(),
            stats: Default::default(),
            console: Default::default(),
            ui,
            prefs,
            server: Server::default(),
            serial: 0,
            pending: HashMap::new(),
            latest: 0,
            ready: false,
            children: Default::default(),
            identity: Value::Null,
            login: 0,
            index_serial: 0,
            importing: false,
            inbox: inbox::Inbox {
                limit: 40,
                ..Default::default()
            },
            web: chat::Web::default(),
            native: Default::default(),
            chats: vec![],
            models: vec![],
            cursor: Value::Null,
            browser_threads: HashSet::new(),
            settings: budget::Settings::load(),
        };
        c.connect(true);
        c.restore_saved_plan();
        c.sync();
        c
    }
    fn request(&mut self, req: Request, method: &str, params: Value) {
        if !self.server.connected()
            || (!self.ready && !matches!(req, Request::Init | Request::Account(_)))
        {
            return;
        }
        self.serial += 1;
        if req.local() {
            self.tasks.requests.insert(self.serial, self.active.tx.page);
        }
        self.pending.insert(self.serial, req);
        self.server
            .send(json!({"method":method,"id":self.serial,"params":params}));
    }
    fn list(&mut self, more: bool) {
        self.latest += 1;
        let mut params = json!({"limit":40,"archived":self.inbox.archived,"currentAccountOnly":true,"modelProviders":[],"sortKey":"updated_at"});
        if let Some(scope) = &self.inbox.scope {
            scope.apply(&mut params)
        }
        let query = self.ui.search.text().trim().to_owned();
        if self.inbox.query != query {
            self.inbox.reset_page(query.clone());
            self.inbox.codex.clear();
            self.cursor = Value::Null;
            if self.foreground {
                self.render_list();
            }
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
        if let Some(id) = &self.active.id {
            self.active.phase = Phase::Loading;
            self.ui.message("Loading messages…", false);
            self.request(
                Request::History(more),
                "thread/turns/list",
                server::history(id, &self.active.older),
            );
        }
    }
    fn visible_page(&self) -> bool {
        self.foreground || self.popout
    }
    fn sync(&self) {
        if !self.visible_page() {
            return;
        }
        let idle = self.active.phase == Phase::Idle;
        let busy = self.active.phase == Phase::Running;
        let stopping_available = busy || (idle && self.active.goal.running());
        let available = self.ready && idle;
        let u = &self.ui;
        let enabled = !self.web.active;
        if self.foreground && self.ready {
            u.connection.status(
                enabled && self.active.interrupted,
                self.active.id.is_some(),
                idle,
            );
        }
        if self.foreground {
            self.goal_sync();
            let s = &self.settings;
            let b = &self.active.budget;
            u.usage.configure(s.display, b.reserve, enabled);
            u.explore
                .set_visible(enabled && !self.active.path.is_empty());
            u.workspaces.set_budget(
                s,
                u.usage.meter(),
                b.limit,
                b.used,
                enabled,
                self.tasks.navigation,
            );
            self.sync_visits();
            u.list.set_sensitive(self.can_navigate());
            u.new.set_sensitive(self.can_navigate());
        }
        u.suggestions
            .context(enabled && self.ready && (idle || busy), &self.active.path);
        u.picker
            .enable(enabled && available && !self.branching_current() && !u.expanded());
        u.folder.set_sensitive(idle && self.active.id.is_none());
        u.unpin
            .set_visible(self.active.id.is_none() && !self.active.automatic);
        u.unpin.set_sensitive(idle);
        u.browser
            .set_sensitive(idle && (self.active.id.is_none() || self.active.browser_registered));
        u.older
            .set_sensitive(available && !self.active.goal.running());
        u.older.set_visible(!self.active.older.is_null());
        u.mode.set_sensitive(self.access_enabled());
        u.review.set_sensitive(idle);
        u.plan.set_sensitive(idle && self.active.proposal.is_none());
        u.proposal.bar.set_sensitive(idle);
        u.approvals
            .set_sensitive(self.ready && (idle || busy) && !self.active.incoming);
        u.attachments.set_sensitive(idle || busy);
        u.model.set_sensitive(available);
        u.effort
            .set_sensitive(available && !self.active.efforts.is_empty());
        let hint = if self.active.access.checking() {
            "Checking chat access…"
        } else if !idle {
            "Access and review are locked during a task."
        } else if self.active.goal.running() {
            "Pause the goal to change access."
        } else if self.ready && self.model().is_none() {
            "Select a model to choose reasoning."
        } else {
            ""
        };
        if u.settings_hint.text() != hint {
            u.settings_hint.set_label(hint);
            u.settings_hint.set_visible(!hint.is_empty());
        }
        u.prompt.set_editable(idle || busy);
        u.spinner.set_visible(!idle);
        u.progress.attention(
            u.questions.count(),
            self.active.reviews.counts().0,
            self.active.phase == Phase::Stopping,
        );

        u.send.set_sensitive(
            stopping_available
                || (available
                    && !self.blocked()
                    && u.attachments.ready()
                    && (!content(&u.prompt).trim().is_empty()
                        || !u.attachments.is_empty()
                        || self.active.proposal.is_some())),
        );
        u.action.set_text(if stopping_available {
            "■  STOP"
        } else {
            "▷  SEND"
        });
        u.send.set_tooltip_text(Some(if self.active.goal.running() {
            "Pause goal and stop the current turn"
        } else if busy {
            "Stop turn"
        } else {
            "Send  ·  Enter     New line  ·  Shift+Enter"
        }));
        self.web_sync();
        self.flow_sync();
        self.picker_sync();
        if self.foreground {
            self.management_sync();
        }
    }
    fn dismiss_questions(&mut self) {
        for (id, result) in self.ui.questions.drain() {
            self.server.send(json!({"id":id,"result":result}));
        }
    }
    fn reset(&mut self) {
        if self.foreground {
            self.decisions.close();
        }
        self.ui.progress.reset();
        self.ui.set_expanded(false);
        self.active.interrupted = false;
        self.active.review_roots.clear();
        self.active.code_review = None;
        self.active.goal.reset();
        self.active.terminals.reset();
        self.active.git_changes.reset();
        self.active.agents.reset();
        self.active.memory.reset();
        self.active.flow.close_manager();
        self.active.tools.reset();
        self.active.skills.reset();
        self.active.picker.reset();
        self.ui.recall.reset();
        if self.foreground {
            self.ui.preview.leave_workspace();
        }
        self.ui.suggestions.reset();
        self.active.receipts.reset_view();
        self.web.clear();
        self.active.active_model.clear();
        self.active.plan_sent = false;
        self.proposal(None);
        self.active.compacting = false;
        self.ui.plan.set_active(false);
        self.ui.mode.set_selected(0);
        self.dismiss_questions();
        self.active.budget = budget::Budget::draft();
        self.active.tokens = Value::Null;
        self.active.handoff = None;
        self.active.log.context(None, &self.active.tx);
        self.active.path.clear();
        self.active.automatic = true;
        self.ui.project("");
        self.active.browser.reset();
        self.active.browser_registered = false;
        self.retire_requests(self.active.tx.page);
        self.active.reviews.clear();
        self.active.retrying = None;
        self.draw_reviews();
        self.ui.browser.set_active(false);
        self.active.id = None;
        self.active.phone_id = glib::uuid_string_random().to_string();
        self.active.phone_delivery = Default::default();
        self.active.attached = false;
        self.active.access = Default::default();
        self.active.turn = None;
        self.active.incoming = false;
        self.active.older = Value::Null;
        self.active.log.reset();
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
        self.active.efforts = self
            .model()
            .map(|m| {
                items(&m["supportedReasoningEfforts"])
                    .iter()
                    .filter_map(|v| v["reasoningEffort"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut names = vec!["Reasoning"];
        names.extend(self.active.efforts.iter().map(String::as_str));
        let key = self
            .model()
            .and_then(|m| m["model"].as_str())
            .unwrap_or_default();
        let selected = self.active.composer.effort_index(key, &self.active.efforts);
        self.ui.set_choice(&self.ui.effort, Some(&names), selected);
    }
    fn explore(&self) {
        if self.active.path.is_empty() {
            self.ui.message(
                "Choose a project or send your first message to create a folder.",
                false,
            );
        } else {
            self.ui
                .preview
                .explore(PathBuf::from(&self.active.path), &self.active.tx);
        }
    }
    fn command(&mut self, cmd: commands::Command) -> bool {
        use commands::Command;
        let plan = matches!(cmd, Command::Plan(_));
        match cmd {
            Command::Plan(text) | Command::Default(text) => {
                if plan && self.active.proposal.is_some() {
                    self.ui.message(
                        "Remove the attached plan before switching back to Plan mode.",
                        true,
                    );
                    return true;
                }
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
                    self.ui.prompt.buffer().set_text("");
                    emit(&self.active.tx, Event::New);
                }
            }
            Command::Actions | Command::Activity => {
                self.ui.prompt.buffer().set_text("");
                if cmd == Command::Actions {
                    self.show_actions();
                } else {
                    self.show_activity();
                }
            }
            Command::Prompts => {
                self.ui.prompt.buffer().set_text("");
                self.saved_prompts();
            }
            Command::Dictate => {
                self.ui.prompt.buffer().set_text("");
                self.dictate();
            }
            Command::Approvals => {
                self.ui.prompt.buffer().set_text("");
                self.show_approvals();
            }
            Command::Progress => {
                self.ui.prompt.buffer().set_text("");
                self.show_progress();
            }
            Command::Drafts => {
                self.ui.prompt.buffer().set_text("");
                self.show_drafts();
            }
            Command::Export => {
                self.ui.prompt.buffer().set_text("");
                self.open_export();
            }
            Command::Artifacts => {
                self.ui.prompt.buffer().set_text("");
                self.active.log.files(&self.ui.window);
            }
            Command::Manage => {
                self.ui.prompt.buffer().set_text("");
                self.batch_action(management::batch::Action::Open);
            }
            Command::Sections => {
                self.ui.prompt.buffer().set_text("");
                self.section_action(sections::Action::Open);
            }
            Command::Files => {
                self.ui.prompt.buffer().set_text("");
                self.explore();
            }
            Command::SkillList => {
                self.ui.prompt.buffer().set_text("");
                self.skill_action(skill_manager::Action::Open);
            }
            Command::Shell => {
                self.ui.prompt.buffer().set_text("");
                self.console_action(console::Action::Open);
            }
            Command::Skills => {
                self.ui.prompt.grab_focus();
                self.ui.prompt.buffer().set_text("$");
            }
            Command::Queue
            | Command::ServerQueue
            | Command::Tabs
            | Command::Tasks
            | Command::Jump
            | Command::Bookmarks => {
                self.ui.prompt.buffer().set_text("");
                match cmd {
                    Command::Queue => self.flow_action(flow::Action::Open),
                    Command::ServerQueue => {
                        self.server_queue_action(flow::server_queue::Action::Open)
                    }
                    Command::Tabs => self.tab_action(tabs::Action::Overview),
                    Command::Jump => self.open_jump(),
                    Command::Bookmarks => self.bookmark_panel(None),
                    _ => self.board_action(board::Action::Open),
                }
            }
            Command::Changes => {
                self.ui.prompt.buffer().set_text("");
                self.open_changes();
            }
            Command::Worktrees => {
                self.ui.prompt.buffer().set_text("");
                self.open_worktrees();
            }
            Command::Memory => {
                self.ui.prompt.buffer().set_text("");
                self.memory_open();
            }
            Command::Agents => {
                self.ui.prompt.buffer().set_text("");
                self.agents_open();
            }
            Command::Terminals => {
                self.ui.prompt.buffer().set_text("");
                self.terminals_open();
            }
            Command::Mcp | Command::Resources | Command::Apps | Command::Plugins => {
                self.ui.prompt.buffer().set_text("");
                self.tools_open(match cmd {
                    Command::Apps => tools::Kind::Apps,
                    Command::Resources => tools::Kind::Resources,
                    Command::Plugins => tools::Kind::Plugins,
                    _ => tools::Kind::Mcp,
                });
            }
            Command::Model => {
                self.ui.prompt.buffer().set_text("");
                self.picker_action(model_picker::Action::Open);
            }
            Command::Usage => {
                self.ui.prompt.buffer().set_text("");
                self.stats_action(stats::Action::Open);
            }
            Command::Status => {
                self.ui.prompt.buffer().set_text("");
                self.status();
            }
            Command::Goal(seed) => {
                if seed.is_empty() {
                    self.ui.prompt.buffer().set_text("");
                }
                self.goal_open(seed);
            }
            Command::Review(seed) => self.code_review_open(Some(seed)),
            Command::Fork => {
                self.ui.prompt.buffer().set_text("");
                self.branch_open_chat();
            }
            Command::Diff => {
                self.ui.prompt.buffer().set_text("");
                if let Some(patch) = self.active.log.review() {
                    self.ui.preview.diff(patch, self.comment_target());
                } else {
                    self.ui
                        .message("No changes to review in the loaded turns.", false);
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
                } else if self.active.id.is_some() {
                    self.active.compacting = true;
                    self.active.staged.clear();
                    self.begin_turn();
                } else {
                    self.ui
                        .message("Send a message in this chat before compacting it.", true);
                }
            }
        }
        true
    }
    fn dictate(&self) {
        if self.visible_page() && self.ui.prompt.is_mapped() && self.ui.prompt.is_editable() {
            dictation::open(&self.ui.window, &self.ui.prompt);
        }
    }
    fn send(&mut self) {
        if self.web.active {
            self.web_send();
            return;
        }
        if !self.ready || self.active.phase != Phase::Idle || self.branching_current() {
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
        self.active.staged = content(&self.ui.prompt);
        if !self.ui.attachments.ready()
            || (self.active.staged.trim().is_empty()
                && self.ui.attachments.is_empty()
                && self.active.proposal.is_none())
        {
            return;
        }
        if !self.ui.attachments.validate() {
            return;
        }
        if self.ensure_project() {
            self.begin_turn();
        }
    }
    fn ensure_project(&mut self) -> bool {
        if self.active.path.is_empty() && self.active.id.is_none() && self.active.automatic {
            match self.ui.workspaces.allocate() {
                Ok(path) => {
                    self.active.path = path.display().to_string();
                    self.ui.folder.set_tooltip_text(Some(&self.active.path));
                }
                Err(e) => {
                    self.ui.message(&e, true);
                    return false;
                }
            }
        }
        if !std::path::Path::new(&self.active.path).is_dir() {
            self.ui.message("Project folder is unavailable.", true);
            return false;
        }
        true
    }
    fn begin_turn(&mut self) {
        if self.active.goal.preparing.is_none()
            && !self.active.attached
            && self.active.goal.checking()
        {
            self.finish();
            self.ui.message(
                "Checking the saved goal. Please send again in a moment.",
                false,
            );
            return;
        }
        if self.active.goal.preparing.is_none()
            && (self.active.goal.active() || self.active.goal.busy())
        {
            self.finish();
            self.ui
                .message("Pause or resume the goal first  ·  Ctrl+Shift+G", true);
            return;
        }
        self.active.phase = Phase::Starting;
        self.ui.message("Starting…", false);
        if !self.active.attached {
            let mut args = server::start(
                &self.active.path,
                self.active.id.as_deref(),
                self.ui.mode.selected() == 1,
                self.ui.reviewer(),
            );
            if self.active.id.is_none() && self.ui.browser.is_active() {
                args["dynamicTools"] = json!([browser::spec()]);
            }
            if self.active.id.is_some() {
                self.check_before_resume(args);
            } else {
                self.request(Request::Attach, "thread/start", args);
            }
        } else {
            self.start_turn();
        }
    }
    fn attached(&mut self, id: &str) {
        let new_chat = self.active.id.is_none();
        self.active.id = Some(id.to_owned());
        if new_chat && (self.active.budget.limit.is_some() || self.active.budget.reserve.is_some())
        {
            self.save_budget();
        }
        self.active.attached = true;
        self.active.access.confirm(self.ui.mode.selected() == 1);
        if new_chat && self.foreground {
            self.render_list();
        }
        self.start_turn();
    }
    fn start_turn(&mut self) {
        if self.active.goal.preparing.is_some() {
            self.goal_prepare();
            return;
        }
        if self.blocked() {
            self.finish();
            return;
        }
        if self.active.code_review.is_some() {
            self.request(
                Request::ConfigureReview,
                "thread/settings/update",
                self.default_settings(),
            );
            return;
        }
        if self.active.compacting {
            self.ui.message("Compacting context…", false);
            self.request(
                Request::Compact,
                "thread/compact/start",
                json!({"threadId":self.active.id}),
            );
            return;
        }
        let model = self.model().and_then(|m| m["model"].as_str());
        let effort = self
            .active
            .efforts
            .get((self.ui.effort.selected() as usize).wrapping_sub(1))
            .map(String::as_str);
        let mut args = server::turn(
            self.active.id.as_deref().unwrap(),
            &self.active.staged,
            model,
            effort,
            self.ui.reviewer(),
        );
        let plan = self.ui.plan.is_active();
        if plan || self.active.plan_sent {
            let selected = model
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (!self.active.active_model.is_empty())
                        .then_some(self.active.active_model.as_str())
                })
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
        if self.active.flow.launch.is_none() && self.active.retrying.is_none() {
            if !self.ui.attachments.validate() {
                self.finish();
                return;
            }
            self.ui.attachments.append_to(&mut args);
            suggestions::append(
                &mut args["input"],
                &self.active.staged,
                &self.ui.attachments.references(&self.active.path),
            );
        }
        server::apply_app_context(&mut args, self.active.automatic);
        self.request(Request::Turn, "turn/start", args);
    }
    fn show_progress(&self) {
        if self.visible_page()
            && !self.web.active
            && !self
                .ui
                .progress
                .open(&self.ui.window, &self.ui.title.text(), &self.active.tx)
        {
            self.ui.message(
                "Progress appears after you start a turn in this chat.",
                false,
            );
        }
    }
    fn running(&mut self, id: &str) {
        if self.active.phase != Phase::Starting || id.is_empty() {
            return;
        }
        self.active.interrupted = false;
        self.active.turn = Some(id.into());
        self.active.phone_delivery.turn_started();
        self.active.phase = Phase::Running;
        self.ui.show_chat(true);
        self.active.log.bind_thread(&self.active.id);
        self.active
            .log
            .context(Some(&self.active.path), &self.active.tx);
        self.active.log.turn(id);
        self.ui.progress.begin();
        if self.active.code_review.is_some() {
            self.review_running();
            return;
        }
        if self.active.compacting {
            self.ui.message("Compacting context…", false);
            return;
        }
        self.active.plan_sent = self.ui.plan.is_active();
        if let Some(model) = self.model().and_then(|m| m["model"].as_str()) {
            self.active.active_model = model.to_owned();
        }
        if self.flow_running() {
            // The queued input owns its files and must not clear the live draft.
        } else if let Some(review) = self.active.retrying.take() {
            self.active.reviews.grant(&review);
            // Keep any separately composed draft private during a retry.
            let files = review
                .call
                .as_ref()
                .and_then(|c| c.args["uploadPath"].as_str())
                .map(str::to_owned)
                .into_iter()
                .collect();
            self.active.browser.begin("", files);
            self.active.log.user(&self.active.staged);
        } else {
            if self.ui.browser.is_active() {
                self.active
                    .browser
                    .begin(&self.active.staged, self.ui.attachments.paths());
            }
            self.ui.recall.submitted(&self.active.staged);
            self.active
                .log
                .user_with_files(&self.active.staged, &self.ui.attachments.labels());
            self.active
                .log
                .attached(self.ui.attachments.paths(), self.ui.attachments.pasted());
            self.ui.attachments.clear();
            self.ui.set_expanded(false);
            self.ui.prompt.buffer().set_text("");
        }
        self.active.staged.clear();
        self.ui.message("Working…", false);
        self.ui.bottom();
        self.enforce();
    }
    fn finish(&mut self) {
        self.active.phone_delivery.fail_pending();
        self.decisions
            .end_turn(self.active.id.as_deref(), self.active.turn.as_deref());
        self.ui.progress.finish("ENDED");
        self.active.picker.reset();
        self.active.code_review = None;
        self.active.goal.outcome = None;
        self.active.goal.preparing = None;
        self.active.log.finish_turn();
        self.active.flow.finish();
        self.active.compacting = false;
        self.dismiss_questions();
        self.active.handoff = None;
        self.active.turn = None;
        self.active.incoming = false;
        self.active.phase = Phase::Idle;
        self.active.changes.clear();
        self.active.browser.end();
        self.active.reviews.finish();
        if let Some(r) = self.active.retrying.take() {
            self.active.reviews.push(r, &self.active.tx);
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
        if self.foreground
            && !gtk::prelude::GtkWindowExt::focus(&self.ui.window).is_some_and(|f| {
                f.is::<gtk::Entry>()
                    || f.ancestor(gtk::Entry::static_type()).is_some()
                    || f.ancestor(gtk::SearchEntry::static_type()).is_some()
                    || f.is::<gtk::TextView>()
            })
        {
            self.ui.prompt.grab_focus();
        }
    }
    fn blocked(&self) -> bool {
        if self.web.active {
            return false;
        }
        let mut meter = self.ui.usage.meter();
        meter.reserve = self.active.budget.reserve;
        self.active.budget.blocked() || meter.reached()
    }
    fn budget_notice(&self) -> &'static str {
        if self.active.budget.blocked() {
            budget::REACHED
        } else if self
            .active
            .budget
            .reserve
            .is_some_and(|r| self.ui.usage.meter().lookup(r.window).is_none())
        {
            "Waiting for account usage · refresh or clear the stopper"
        } else {
            "Stopper reached · drag it lower or to the bottom to clear"
        }
    }
    fn save_budget(&self) -> bool {
        if let Some(id) = &self.active.id
            && let Err(e) = self.active.budget.save(id)
        {
            self.ui
                .message(&format!("Chat budget only applied in memory · {e}"), true);
            return false;
        }
        true
    }
    fn limit(&mut self, limit: Option<u64>, reserve: Option<usage::Reserve>) -> bool {
        if self.active.budget.limit == limit && self.active.budget.reserve == reserve {
            return true;
        }
        let blocked = self.blocked();
        self.active.budget.set(limit);
        self.active.budget.reserve = reserve;
        if !self.blocked() {
            self.active.handoff = None;
            if blocked {
                self.ui.message(
                    if self.active.phase == Phase::Idle {
                        "Chat budget updated"
                    } else {
                        "Budget updated · a stop already sent cannot be recalled."
                    },
                    false,
                );
            }
        }
        let saved = self.save_budget();
        self.enforce();
        saved
    }
    fn interrupt(&mut self) {
        if !self.active.incoming {
            self.pause_goal(self.blocked());
        }
        if self.active.phase != Phase::Running {
            return;
        }
        let (Some(thread), Some(turn)) = (
            self.active.id.clone(),
            self.active.stop_id().map(String::from),
        ) else {
            return;
        };
        self.active.handoff = None;
        self.active.browser.reset();
        self.retire_steers();
        self.active.reviews.clear();
        self.draw_reviews();
        self.dismiss_questions();
        self.active.flow.pause();
        if let Some(job) = &mut self.active.code_review {
            job.stopping();
        }
        self.active.phase = Phase::Stopping;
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
            json!({"threadId":self.active.id,"turnId":self.active.stop_id()}),
        );
    }
    fn expire(&mut self, serial: u64) {
        // A refreshed quota can recover while a wrap-up is in progress.
        // Keep the promised deadline unless the user changes the budget
        // or the turn ends (both clear the recorded handoff).
        if self.active.handoff == Some(serial) {
            self.interrupt();
        }
    }
    fn usage_changed(&mut self, was_blocked: bool) {
        if was_blocked
            && !self.blocked()
            && self.active.phase == Phase::Idle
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
        self.check_other_budgets();
        self.refresh_stats_limits();
    }
    fn enforce(&mut self) {
        if !self.blocked() || self.active.handoff.is_some() || self.active.incoming {
            return;
        }
        self.pause_goal(true);
        if self.active.phase != Phase::Running {
            if self.active.phase == Phase::Idle {
                self.ui.message(self.budget_notice(), false);
            }
            return;
        }
        Alert::Limit.send(self);
        if self.active.code_review.is_some() {
            // The server rejects turn/steer on review turns.
            return self.interrupt();
        }
        let Some((secs, note)) = self.settings.handoff() else {
            return self.interrupt();
        };
        let (Some(thread), Some(turn)) = (&self.active.id, &self.active.turn) else {
            return;
        };
        let params = server::steer(thread, turn, note);
        // Release outstanding approval waits before asking for the handoff.
        self.dismiss_questions();
        for mut r in self.active.reviews.take_pending() {
            self.answer(&mut r, false, false);
        }
        self.draw_reviews();
        let serial = self.serial + 1;
        self.active.flow.pause();
        self.active.handoff = Some(serial);
        self.request(Request::BudgetSteer(serial), "turn/steer", params);
        self.ui.message("Chat budget reached · wrapping up…", false);
        let tx = self.active.tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(secs), move || {
            emit(&tx, Event::BudgetExpired(serial))
        });
    }
    fn event(&mut self, e: Event) {
        match e {
            Event::Companion(action) => self.phone_event(action),
            Event::PlanRestored(reply) => self.native_reply(*reply),
            Event::Tab(action) => self.tab_action(action),
            Event::Access(write) => self.access_changed(write),
            Event::AccessTimeout(token) => self.access_timeout(token),
            Event::QueueCheckTimeout(token) => self.queue_check_timeout(token),
            Event::Dictate => self.dictate(),
            Event::Goal(action) => self.goal_action(action),
            Event::Agents(action) => self.agents_action(action),
            Event::Memory(action) => self.memory_action(action),
            Event::Changes => self.open_changes(),
            Event::Worktrees => self.open_worktrees(),
            Event::UseWorktree(target) => self.use_worktree(target),
            Event::Terminals(action) => self.terminals_action(action),
            Event::Tools(action) => self.tools_action(action),
            Event::Skills(action) => self.skill_action(action),
            Event::Console(action) => self.console_action(action),
            Event::ShowExport => self.open_export(),
            Event::ChatFiles if self.visible_page() => {
                if self.web.active {
                    self.ui
                        .message("Open a Codex chat to browse its files.", false);
                } else {
                    self.active.log.files(&self.ui.window);
                }
            }
            Event::Sections(a) => self.section_action(a),
            Event::Export(action) => self.export_action(action),
            Event::CodeReview(action) => self.code_review_action(action),
            Event::Viewed => self.viewed(),
            Event::Chat(input) => self.chat_input(input),
            Event::NativeList(epoch, offset, result) => {
                self.native_list_reply(epoch, offset, result)
            }
            Event::Web(serial, op, data) => self.web_reply(serial, op, data),
            Event::ChoosePreview => self.choose_file(false),
            Event::HistorySearch => self.history_search(),
            Event::HistoryHit(id, query) => self.open_search_hit(id, query),
            Event::Suggest(n) if self.visible_page() && self.ready && !self.web.active => {
                if let Some((method, params)) = self.ui.suggestions.query(n) {
                    self.request(Request::Suggest(n), method, params);
                }
            }
            Event::Explore if self.foreground && !self.web.active => self.explore(),
            Event::AttachWorkspace(selection) if self.foreground && !self.web.active => {
                if selection.files.iter().all(|s| self.ui.preview.accepts(s)) {
                    self.ui.attachments.workspace(selection);
                }
            }
            Event::Board(action) => self.board_action(action),
            Event::Jump => self.open_jump(),
            Event::Bookmarks(mark) => self.bookmark_panel(mark),
            Event::OpenBookmark(login, key) => self.open_bookmark(login, key),
            Event::Quote(text) if self.visible_page() => self.quote(&text),
            Event::PreviewImage(name, bytes) => {
                if self.foreground {
                    self.ui.preview.image(name, bytes);
                }
            }
            Event::Preview(path) => self.ui.preview.open(path),
            Event::PreviewLine(path, line) => self.ui.preview.open_line(path, line as usize),
            Event::Diff(text) if self.foreground => {
                self.ui.preview.diff(text, self.comment_target())
            }
            Event::UsePlan(text) if self.foreground => self.new_from_plan(text),
            Event::ShowPlan if self.foreground => {
                if let Some(text) = &self.active.proposal {
                    self.ui.preview.canvas("markdown".into(), text.clone());
                }
            }
            Event::RemovePlan if self.active.phase == Phase::Idle => {
                self.proposal(None);
                self.ui.prompt.grab_focus();
                self.ui.message("", false);
            }
            Event::Canvas(lang, text) => self.ui.preview.canvas(lang, text),
            Event::BlankCanvas => self.ui.preview.reopen(),
            Event::Stats(action) => self.stats_action(action),
            Event::UsageTimeout(id) => {
                if matches!(self.pending.get(&id), Some(Request::Usage(_)))
                    && let Some(req) = self.pending.remove(&id)
                {
                    self.response(req, &Value::Null);
                }
            }
            Event::UsageTick(full) => {
                let reset_due = self.ui.usage.tick();
                if full || reset_due || self.uses_reserve() {
                    self.usage_read();
                }
            }
            Event::Manage(a) => self.manage(a),
            Event::Select(action) => self.batch_action(action),
            Event::Drafts => self.show_drafts(),
            Event::Actions => self.show_actions(),
            Event::Activity => self.show_activity(),
            Event::Approvals => self.show_approvals(),
            Event::Progress => self.show_progress(),
            Event::SavedPrompts => self.saved_prompts(),
            Event::InsertPrompt(value) => self.insert_prompt(value),
            Event::ReviewComment(value) => self.insert_review_comment(value),
            Event::OpenAlert(id) => self.open_alert(id),
            Event::RestoreDraft(target) => self.open_draft(target),
            Event::Recover(login, action) => self.recovery_action(login, action),
            Event::Autosave => self.flush_recovery(),
            Event::Flow(a) => self.flow_action(a),
            Event::Preferences => self.preferences_changed(),
            Event::Adjust(action) => self.picker_action(action),
            Event::RemoteConflict(_) => self.ui.remote.conflict(),
            Event::RemoteTimeout(id) => {
                if matches!(self.pending.get(&id), Some(Request::Remote(_)))
                    && let Some(Request::Remote(op)) = self.pending.remove(&id)
                {
                    self.ui.remote.timeout(op);
                }
                return;
            }
            Event::FocusAnswer => {
                if self.visible_page() && self.ui.questions.focus() {
                    self.ui.dismiss_drawer();
                }
            }
            Event::Answer(id, result)
                if self.active.phase == Phase::Running && self.ui.questions.resolve(&id) =>
            {
                self.ui.prompt.grab_focus();
                self.server.send(json!({"id":id,"result":result}));
                self.ui.message("Working…", false);
            }
            Event::Reserve(r) if !self.web.active => {
                self.limit(self.active.budget.limit, r);
            }
            Event::BudgetSettings(epoch, mode, reserve, limit, display) => {
                self.settings = budget::Settings { mode, display };
                if self.tasks.navigation != epoch {
                    self.ui.message(
                        "Chat changed. Reopen Chat budgets to set a limit for this conversation.",
                        true,
                    );
                } else if !self.web.active {
                    self.limit(limit, reserve);
                }
                self.ui
                    .usage
                    .configure(display, self.active.budget.reserve, !self.web.active);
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
                if let Some(id) = self.active.id.clone().filter(|_| !self.web.active) {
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
                            self.ui.history_search.local_changed();
                            self.tasks.refresh_chat_cache = true;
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
                    self.active.browser.reset();
                }
                if self.active.phase == Phase::Idle {
                    self.ui.message(match (self.ui.browser.is_active(),self.ui.reviewer()){
                        (false,_)=>"",
                        (true,server::Reviewer::Automatic)=>"Browser on · Auto review covers routine steps. Sign in and finish checkout yourself.",
                        (true,server::Reviewer::Manual)=>"Browser on · You review navigation, clicks, typing and transfers.",
                    },false);
                }
            }
            Event::BrowserDone(call, reply) => {
                if self.active.phase != Phase::Running
                    || self.active.turn.as_deref() != Some(&call.turn)
                {
                    return;
                }
                self.active.browser.done(&reply);
                let ok = reply["ok"] == true;
                let output = string(&reply["text"]);
                self.server.send(call.reply(ok, output));
                if !ok {
                    self.ui.message(output, true);
                }
            }
            Event::SignIn(action) => {
                if let Some((req, method, args)) = self.ui.sign_in.action(action) {
                    self.request(Request::SignIn(req), method, args);
                }
            }
            Event::Remote(action) => {
                if let Some((req, method, args)) = self.ui.remote.action(action) {
                    let before = self.serial;
                    self.request(Request::Remote(req), method, args);
                    if self.serial != before {
                        let (id, tx) = (self.serial, self.active.tx.channel.clone());
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(12),
                            move || {
                                let _ = tx.unbounded_send(Event::RemoteTimeout(id));
                            },
                        );
                    } else {
                        self.ui.remote.timeout(req);
                    }
                }
                return;
            }
            Event::Offline(_) => {
                self.disconnected("Codex disconnected. Unsent drafts are still here.")
            }
            Event::Reconnect => self.connect(false),
            Event::ConnectTimeout(_) if !self.ready => {
                self.disconnected("Codex did not respond. Check the backend and retry.")
            }
            Event::Reload => self.reload_interrupted(),
            Event::Acknowledge => self.active.interrupted = false,
            Event::ExpandDraft => {
                if self.visible_page() && self.ui.prompt.is_mapped() {
                    self.ui.dismiss_drawer();
                    self.ui.set_expanded(!self.ui.expanded());
                }
            }
            Event::New => self.navigate(None),
            Event::Reveal(web, id) => self.reveal(web, &id, None),
            Event::Cycle(back) => self.cycle(back),
            Event::Travel(back) => self.travel(back),
            Event::RememberChat(login, on) => self.remember_chat(login, on),
            Event::Send
                if self.active.phase == Phase::Running
                    && !self.web.active
                    && matches!(
                        commands::parse(&content(&self.ui.prompt)),
                        Some(commands::Command::Goal(_))
                    ) =>
            {
                self.goal_open(String::new());
            }
            Event::Send if self.active.phase == Phase::Running => {
                use commands::Command;
                if self.visible_page()
                    && self.ready
                    && !self.web.active
                    && let Some(
                        cmd @ (Command::Queue
                        | Command::Tabs
                        | Command::ServerQueue
                        | Command::Tasks
                        | Command::Actions
                        | Command::Activity
                        | Command::Approvals
                        | Command::Prompts
                        | Command::Dictate
                        | Command::Progress
                        | Command::Drafts
                        | Command::Files
                        | Command::Jump
                        | Command::Bookmarks
                        | Command::Terminals
                        | Command::Shell
                        | Command::SkillList
                        | Command::Changes
                        | Command::Worktrees
                        | Command::Memory
                        | Command::Agents
                        | Command::Apps
                        | Command::Mcp
                        | Command::Plugins
                        | Command::Export
                        | Command::Artifacts
                        | Command::Model
                        | Command::Usage
                        | Command::Resources
                        | Command::Status
                        | Command::Manage
                        | Command::Sections),
                    ) = commands::parse(&content(&self.ui.prompt))
                {
                    self.command(cmd);
                } else {
                    self.flow_action(flow::Action::Steer)
                }
            }
            Event::Send => self.send(),
            Event::RunCommand(name) => {
                // A popup selection must never send a draft typed in the
                // meantime or become a steering message on a running turn.
                if self.ready
                    && self.visible_page()
                    && !self.web.active
                    && self.active.phase == Phase::Idle
                    && !self.branching_current()
                    && content(&self.ui.prompt) == name
                    && let Some(cmd) = commands::parse(name)
                {
                    self.command(cmd);
                }
            }
            Event::Action if self.web.active && self.web.streaming.is_some() => {
                self.stop_native_stream()
            }
            Event::Action if self.active.phase == Phase::Running || self.active.goal.running() => {
                self.interrupt()
            }
            Event::Action => self.send(),
            Event::Filter(filter) => self.filter_recent(filter),
            Event::Search => self.list(false),
            Event::Refresh if !self.ready => self.connect(false),
            Event::Refresh => {
                self.list(false);
                self.usage_read();
                self.desktop_read();
                if self.native.connected() {
                    self.native_list(0);
                } else if self.web.started() && self.web.pending.is_none() && !self.web.busy {
                    self.web.run(chat::Action::List, "", &self.active.tx);
                }
            }
            Event::More => {
                self.inbox.limit += 40;
                if self.native_more()
                    && let Some(next) = self.native.next
                {
                    self.native_list(next);
                }
                if !self.cursor.is_null() && self.inbox.filter != inbox::Filter::ChatGpt {
                    self.list(true);
                } else {
                    self.render_list();
                }
            }
            Event::Older if self.active.phase == Phase::Idle && self.web.active => {
                self.ui.preserve_view();
                self.web.window += 32;
                self.web_render(true);
            }
            Event::Older if self.active.phase == Phase::Idle && !self.active.goal.running() => {
                self.history(true)
            }
            Event::Model => {
                self.efforts();
                self.preferences_changed();
            }
            Event::Automatic if self.active.phase == Phase::Idle && self.active.id.is_none() => {
                if self.foreground {
                    self.ui.preview.leave_workspace();
                }
                self.active.path.clear();
                self.active.automatic = true;
                self.ui.project("");
            }
            Event::Folder(p) if self.active.phase == Phase::Idle && self.active.id.is_none() => {
                if self.foreground {
                    self.ui.preview.leave_workspace();
                }
                self.active.automatic = false;
                self.active.path = p.display().to_string();
                self.ui.project(&self.active.path);
            }
            Event::Open(key) => {
                if let Some(index) = self.chats.iter().position(|row| self.row_key(row) == key)
                    && !self.archived_open(index)
                {
                    self.navigate(Some(self.chats[index].clone()));
                }
            }
            Event::Review(serial, action) => {
                if let Some(mut review) = self.active.reviews.act(serial, action) {
                    if review.late {
                        if action == Choice::Allow {
                            self.retry(review);
                        } else {
                            self.decisions
                                .manual(self.active.id.as_deref(), &review, "Dismissed");
                        }
                    } else if matches!(action, Choice::Expire | Choice::Defer) {
                        self.answer(&mut review, false, true);
                        review.late = true;
                        self.active.reviews.push(review, &self.active.tx);
                        if !self.active.incoming
                            && self.active.phase == Phase::Running
                            && !self.blocked()
                        {
                            self.steer(None);
                        }
                    } else {
                        self.answer(&mut review, action == Choice::Allow, false);
                    }
                }
                self.draw_reviews();
            }
            Event::Rpc(_, mut v) => {
                if let Some(method) = v["method"].as_str() {
                    if !v["id"].is_null() {
                        self.approval(method, &v["id"], &v["params"]);
                    } else {
                        let before = self.active.phase;
                        self.notify(method, &v["params"]);
                        if before == self.active.phase {
                            return;
                        }
                    }
                } else if let Some(id) = v["id"].as_u64()
                    && let Some(req) = self.pending.remove(&id)
                {
                    if matches!(req, Request::History(_) | Request::Reload)
                        && let Some(data) = v
                            .get_mut("result")
                            .and_then(|r| r.get_mut("data"))
                            .and_then(Value::as_array_mut)
                        && (!matches!(req, Request::Reload) || connection::saved_turns(data))
                    {
                        if !matches!(req, Request::History(true)) {
                            self.active.review_roots.clear();
                        }
                        code_review::restore(&mut self.active.review_roots, data);
                    }
                    self.response(req, &v);
                }
            }
            _ => {}
        }
        self.sync();
    }
    fn response(&mut self, req: Request, v: &Value) {
        if matches!(req, Request::Init | Request::Account(_))
            && !self.ready
            && (!v["error"].is_null()
                || !v["result"].is_object()
                || (matches!(req, Request::Account(_))
                    && !connection::verified(&self.identity, &v["result"])))
        {
            self.disconnected("Could not verify this Codex session. Check your sign-in and retry.");
            return;
        }
        if let Request::Access(op) = req {
            return self.access_reply(op, v);
        }
        if let Request::Agents(op) = req {
            return self.agents_reply(op, v);
        }
        if let Request::Memory(op) = req {
            return self.memory_reply(op, v);
        }
        if let Request::Terminals(op) = req {
            return self.terminals_reply(op, v);
        }
        if let Request::Adjust(op) = req {
            return self.picker_reply(op, v);
        }
        if let Request::Console(op) = req {
            return self.console_reply(op, v);
        }
        if let Request::Skills(op) = req {
            return self.skill_reply(op, v);
        }
        if let Request::Tools(op) = req {
            return self.tools_reply(op, v);
        }
        if let Request::Stats(query) = req {
            return self.stats_reply(query, v);
        }
        if let Request::Export(op) = req {
            return self.export_reply(op, v);
        }
        if let Request::Sections(op) = req {
            return self.section_reply(op, v);
        }
        if let Request::Goal(op) = req {
            return self.goal_reply(op, v);
        }
        match &req {
            Request::Suggest(n) => {
                if self.foreground {
                    self.ui.suggestions.response(*n, v);
                }
                return;
            }
            Request::HistorySearch(n) => {
                self.ui.history_search.response(*n, v);
                return;
            }
            Request::Visit(lookup) => return self.visit_reply(lookup, v),
            Request::OpenBookmark(login, epoch, key) => {
                return self.bookmark_reply(*login, *epoch, key, v);
            }
            Request::Locate(login, id, epoch, query) => {
                if *login == self.login {
                    self.located(id, *epoch, &v["result"], query.as_deref());
                }
                return;
            }
            Request::Pins(n, seq) => {
                self.pin_reply(*n, *seq, v);
                return;
            }
            Request::Read(mark) => {
                self.read_reply(mark, &v["result"]);
                return;
            }
            Request::BudgetSteer(serial) => {
                if !v["error"].is_null() {
                    self.expire(*serial);
                }
                return;
            }
            Request::Stop(thread, turn)
                if self.active.id.as_ref() != Some(thread)
                    || self.active.stop_id() != Some(turn.as_str()) =>
            {
                return;
            }
            Request::Image(token, thread) => {
                if self.active.id.as_ref() == Some(thread) {
                    self.active.log.image(*token, &v["result"]);
                }
                return;
            }
            Request::Account(n) | Request::Usage(n) if *n != self.login => return,
            Request::Usage(_) => {
                let data = &v["result"];
                // Unlike sparse notifications, a failed full read invalidates
                // the previous quota. A chat with a stopper needs a reading.
                let was_blocked = self.blocked();
                self.ui.usage.snapshot(if v["error"].is_null() {
                    data
                } else {
                    &Value::Null
                });
                self.usage_changed(was_blocked);
                self.ui
                    .account
                    .set_tooltip_text(Some(&self.ui.usage.summary()));
                if v["error"].is_null()
                    && self.identity.is_object()
                    && data["accountId"].is_string()
                    && self.identity["accountId"] != data["accountId"]
                {
                    self.identity["accountId"] = data["accountId"].clone();
                    self.desktop_read();
                }
                return;
            }
            _ => {}
        }
        if let Request::Batch(op) = req {
            self.batch_reply(op, v);
            return;
        }
        if let Request::Manage(op) = req {
            self.managed(op, v);
            return;
        }
        if let Request::ReopenTab(login, navigation, key) = req {
            self.reopen_reply(login, navigation, key, v);
            return;
        }
        if let Request::QueueCheck(login, args) = req {
            self.queue_checked(login, args, v);
            return;
        }
        if let Request::ServerQueue(op) = req {
            self.server_queue_reply(op, v);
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
        if let Request::SignIn(op) = req {
            self.ui.sign_in.response(op, v);
            return;
        }
        if let Request::Steer {
            thread,
            turn,
            retry,
        } = req
        {
            if self.active.id.as_ref() != Some(&thread) {
                return;
            }
            if let Some(r) = retry {
                if v["error"].is_null() {
                    if self.active.turn.as_ref() == Some(&turn) {
                        self.active.reviews.grant(&r);
                    }
                    self.active.log.user(&r.notice());
                } else if self.active.phase == Phase::Idle && self.active.turn.is_none() {
                    // The initial turn completed while steering was in flight.
                    self.retry(*r);
                } else {
                    self.active.reviews.push(*r, &self.active.tx);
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
                Request::Stop(..) if self.active.turn.is_some() => {
                    self.active.phase = Phase::Running
                }
                Request::History(_) | Request::Reload => {
                    self.cancel_restore();
                    self.active.receipts.reset_view();
                    self.finish();
                }
                _ => self.finish(),
            }
            self.ui.message(error, true);
            return;
        }
        let r = &v["result"];
        match req {
            Request::Goal(_)
            | Request::Access(_)
            | Request::Agents(_)
            | Request::Memory(_)
            | Request::Terminals(_)
            | Request::Tools(_)
            | Request::Console(_)
            | Request::Skills(_)
            | Request::Export(_)
            | Request::Sections(_)
            | Request::Visit(_)
            | Request::OpenBookmark(..)
            | Request::Locate(..)
            | Request::Suggest(..)
            | Request::HistorySearch(..)
            | Request::Pins(..)
            | Request::Read(..)
            | Request::Batch(_)
            | Request::Manage(_)
            | Request::Flow(_)
            | Request::ServerQueue(_)
            | Request::QueueCheck(..)
            | Request::ReopenTab(..)
            | Request::Remote(_)
            | Request::SignIn(_)
            | Request::Adjust(_)
            | Request::Stats(_)
            | Request::Usage(_)
            | Request::Image(..)
            | Request::Steer { .. } => {
                unreachable!()
            }
            Request::Init => {
                self.server
                    .send(json!({"method":"initialized","params":{}}));
                self.account_read();
            }
            Request::Account(_) => {
                let connecting = !self.ready;
                let changed = tasks::different_account(&self.identity, r);
                // account/updated can clear the old identity before the
                // verified account/read arrives. Refresh the catalog then too.
                let refresh = connecting || changed || !self.identity.is_object();
                if changed {
                    self.change_account();
                }
                if connecting {
                    self.ready = true;
                    self.ui.remote.online();
                }
                self.ui.remote.account(r);
                self.ui.sign_in.account(r);
                self.ui.usage.plan(string(&r["account"]["planType"]));
                self.identity = json!({"account":{"type":r["account"]["type"]},"userId":r["userId"],"workspaceRouting":{"chatgptAccountId":r["workspaceRouting"]["chatgptAccountId"]}});
                self.load_recovery();
                self.load_bookmark();
                self.bookmarks.account(&self.identity);
                self.active.receipts.alerts.account(r);
                self.pin_account(r);
                self.desktop_read();
                self.usage_read();
                let name = match string(&r["account"]["type"]) {
                    "chatgpt" => "ChatGPT",
                    "apiKey" => "API key",
                    "" if r["requiresOpenaiAuth"] == true => "Signed out",
                    _ => "Local Codex",
                };
                self.ui.account.set_text(name);
                if refresh {
                    self.list(false);
                    self.request(Request::Models, "model/list", json!({}));
                }
                if connecting {
                    self.connected(changed);
                }
            }
            Request::Models => {
                self.models = items(&r["data"])
                    .iter()
                    .filter(|m| m["hidden"] != true)
                    .cloned()
                    .collect();
                // Every page indexes the shared catalog. Rebuild all menus
                // from each page's own stable identifiers before the next event.
                self.each_page(|c| {
                    c.fill_models();
                    c.sync();
                });
            }
            Request::List(_, more) => {
                if !more {
                    self.inbox.codex.clear();
                }
                self.active.receipts.page(r);
                self.inbox.codex.extend_from_slice(items(&r["data"]));
                if !more {
                    self.refresh_pins();
                }
                self.cursor = r["nextCursor"].clone();
                self.render_list();
                self.viewed();
            }
            Request::History(_) | Request::Reload => {
                let more = matches!(req, Request::History(true));
                if matches!(req, Request::Reload) {
                    if !connection::saved_turns(items(&r["data"])) {
                        self.active.receipts.reset_view();
                        self.finish();
                        self.ui
                            .message("No saved turns available. Kept the current messages.", true);
                        return;
                    }
                    self.active.interrupted = false;
                    self.active.log.reset();
                    self.active.log.bind_thread(&self.active.id);
                    self.active
                        .log
                        .context(Some(&self.active.path), &self.active.tx);
                    self.active.older = Value::Null;
                }
                self.ui.recall.history(items(&r["data"]), more);
                if items(&r["data"])
                    .iter()
                    .flat_map(|t| items(&t["items"]))
                    .any(|i| i["type"] == "dynamicToolCall" && i["tool"] == "native_browser")
                {
                    self.active.browser_registered = true;
                }
                if more {
                    if !items(&r["data"]).is_empty() {
                        self.ui.preserve_view();
                        self.active.log.prepend(items(&r["data"]));
                    }
                } else {
                    for turn in items(&r["data"]).iter().rev() {
                        self.active.log.turn(string(&turn["id"]));
                        for item in items(&turn["items"]) {
                            self.active.log.item(item);
                        }
                    }
                    self.ui.bottom();
                }
                let cursor = &r["nextCursor"];
                self.active.older = if cursor == &self.active.older {
                    Value::Null
                } else {
                    cursor.clone()
                };
                self.finish();
                if self.restore_visit() {
                    return;
                }
                if self.foreground
                    && self
                        .ui
                        .find
                        .load_next(!self.active.older.is_null(), &self.ui.follow)
                {
                    self.history(true);
                    return;
                }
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
                if self.active.id.is_none() {
                    self.active.browser_registered = self.ui.browser.is_active();
                    let title = if let Some(job) = &self.active.code_review {
                        job.title()
                    } else if let Some(goal) = self.active.goal.title() {
                        goal.lines()
                            .next()
                            .unwrap_or("Goal")
                            .chars()
                            .take(80)
                            .collect()
                    } else if let Some(plan) = &self.active.proposal {
                        plan.trim_start()
                            .trim_start_matches('#')
                            .trim_start()
                            .lines()
                            .next()
                            .unwrap_or("Implement the plan")
                            .chars()
                            .take(80)
                            .collect()
                    } else if self.active.staged.trim().is_empty() {
                        self.ui
                            .attachments
                            .labels()
                            .into_iter()
                            .next()
                            .unwrap_or_else(|| "New chat".into())
                    } else {
                        self.active
                            .staged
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
                if self.active.browser_registered {
                    self.browser_threads.insert(id.to_owned());
                }
                if self
                    .active
                    .id
                    .as_deref()
                    .is_some_and(|existing| existing != id)
                {
                    self.finish();
                    self.ui
                        .message("Codex resumed a different chat. Nothing sent.", true);
                    return;
                }
                self.active.active_model = string(&r["model"]).into();
                self.active.plan_sent = r["collaborationMode"]["mode"] == "plan";
                if let Some(plan) = &self.active.proposal
                    && self.active.id.is_none()
                {
                    self.request(
                        Request::PreparePlan(id.into()),
                        "thread/prepareApprovedPlan",
                        json!({"threadId":id,"markdown":plan}),
                    );
                } else {
                    self.attached(id);
                }
            }
            Request::PreparePlan(id) => {
                let Some(text) = plans::prompt(string(&r["prompt"]), &self.active.staged) else {
                    self.finish();
                    self.ui.message(
                        "The server could not prepare the plan. Your draft is still here.",
                        true,
                    );
                    return;
                };
                self.ui.recall.prepared(&text, &self.active.staged);
                self.active.staged = text;
                self.ui.prompt.buffer().set_text(&self.active.staged);
                self.proposal(None);
                self.attached(&id);
            }
            Request::Turn => self.running(string(&r["turn"]["id"])),
            Request::ConfigureReview => self.review_configured(r),
            Request::StartReview => self.review_started(r),
            Request::Compact => {}
            Request::Stop(..) => {}
            Request::BudgetSteer(_) => unreachable!(),
        }
    }
    fn notify(&mut self, m: &str, p: &Value) {
        if m == "command/exec/outputDelta" {
            self.console_output(p);
            return;
        }
        if self.agent_notification(m, p) {
            return;
        }
        if m == "thread/section/changed" {
            self.list(false);
            return;
        }
        if m == "skills/changed" {
            self.ui.suggestions.reset();
            return;
        }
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
        if m == "account/login/completed" {
            if self.ui.sign_in.completed(p) {
                self.account_read();
            }
            return;
        }
        if m == "account/updated" {
            // The server explicitly identifies initial routing discovery as
            // belonging to the same authenticated owner. Keep their work.
            if p["reason"] != "workspaceRoutingReady" {
                self.change_account();
            }
            self.account_read();
            self.list(false);
            self.sync();
            return;
        }
        if m == "thread/readState/changed" {
            let id = string(&p["threadId"]);
            self.active.receipts.update(id, &p["readState"]);
            self.repaint_receipt(false, id);
            self.viewed();
            return;
        }
        if m == "remoteControl/status/changed" {
            self.ui.remote.status(p);
            return;
        }
        if m == "turn/completed" && self.active.id.as_deref() != p["threadId"].as_str() {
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
            self.active.reviews.resolve(&p["requestId"]);
            self.draw_reviews();
            return;
        }
        if self.active.id.is_none() || self.active.id.as_deref() != p["threadId"].as_str() {
            return;
        }
        if m == "thread/queue/changed" {
            self.server_queue_changed(p);
            return;
        }
        if matches!(m, "thread/goal/updated" | "thread/goal/cleared") {
            self.goal_changed(p, m == "thread/goal/cleared");
            return;
        }
        if m == "turn/started" {
            self.access_interrupted();
            let id = string(&p["turn"]["id"]);
            let external = !id.is_empty() && self.cancel_pending_resume();
            if self.active.code_review.is_some() {
                self.review_child(&p["turn"]);
                return;
            }
            if self.active.phase == Phase::Idle && self.active.goal.running() && !id.is_empty() {
                self.goal_turn(id);
                return;
            }
            // Phone-originated turns must not consume the local draft.
            if self.active.phase == Phase::Idle
                && (external || self.ui.remote.connected())
                && !id.is_empty()
            {
                self.active.log.turn(id);
                self.ui.progress.begin();
                self.active.incoming = true;
                self.active.turn = Some(id.into());
                self.active.phase = Phase::Running;
                self.ui.message(
                    if external {
                        "Another turn started. Your message was not sent."
                    } else {
                        "Working remotely…"
                    },
                    false,
                );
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
                || settings["cwd"] != self.active.path
            {
                self.access_interrupted();
                self.active.attached = false;
            }
            return;
        }
        if m == "thread/name/updated" {
            if let Some(name) = p["threadName"].as_str() {
                self.ui.title.set_text(name);
            }
            return;
        }
        let Some(turn) = &self.active.turn else {
            return;
        };
        let review_child = self.active.code_review.is_some()
            && p["turnId"].is_string()
            && p["turnId"].as_str() == self.active.stop_id();
        if let Some(other) = p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str())
            && other != turn
            && !(m == "thread/tokenUsage/updated" && review_child)
        {
            return;
        }
        if m == "thread/tokenUsage/updated" {
            if p["turnId"].as_str() != Some(turn) && !review_child {
                return;
            }
            self.active.tokens = p["tokenUsage"].clone();
            if self.active.budget.observe(&p["tokenUsage"]) {
                self.save_budget();
                self.enforce();
                self.sync();
            }
            return;
        }

        self.ui.progress.notify(m, p);
        let i = &p["item"];
        if matches!(m, "item/agentMessage/delta" | "item/plan/delta")
            || (m == "item/completed" && matches!(string(&i["type"]), "agentMessage" | "plan"))
        {
            self.ui.follow.activity();
        }
        match m {
            "item/agentMessage/delta" | "item/plan/delta" => self
                .active
                .log
                .delta(string(&p["itemId"]), string(&p["delta"])),
            "turn/diff/updated" => self.active.log.diff(string(&p["diff"])),
            "turn/plan/updated" => self.active.log.plan_steps(p),
            "item/mcpToolCall/progress" => self.active.log.progress(p),
            "item/commandExecution/outputDelta" => self.active.log.command_output(p),
            "item/fileChange/patchUpdated" => {
                self.active
                    .changes
                    .insert(string(&p["itemId"]).into(), p["changes"].clone());
            }
            "item/started" => {
                if matches!(
                    string(&i["type"]),
                    "commandExecution" | "webSearch" | "mcpToolCall" | "dynamicToolCall"
                ) {
                    self.active.log.command_start(i);
                }
                let text = activity(i);
                if i["type"] == "fileChange" {
                    self.active
                        .changes
                        .insert(string(&i["id"]).into(), i["changes"].clone());
                }
                if !text.is_empty() {
                    self.ui.message(&text, false);
                }
            }
            "item/completed" => {
                self.flow_delivery(i);
                if self
                    .active
                    .code_review
                    .as_mut()
                    .is_some_and(|job| job.defer(i))
                {
                    return;
                }
                if self.active.incoming {
                    self.ui.recall.item(i);
                }
                if !matches!(string(&i["type"]), "userMessage" | "steeringUserMessage")
                    || self.active.incoming
                {
                    self.active.log.item(i);
                }
                self.ui.message("Working…", false);
            }
            "item/autoApprovalReview/started" => {
                self.auto_review(p, false);
                self.ui.message("Codex is reviewing a request…", false)
            }
            "item/autoApprovalReview/completed" => {
                self.auto_review(p, true);
                let status = string(&p["review"]["status"]);
                self.ui
                    .message(&format!("Auto review · {status}"), status != "approved");
            }
            "turn/completed" => {
                if let Some(job) = self.active.code_review.as_mut()
                    && let Some(item) = job.fallback(&p["turn"])
                {
                    self.active.log.item(&item);
                }
                if !self.goal_intermediate(p) {
                    self.completed(p, true);
                }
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
        if self.active.handoff.is_some() && self.active.phase == Phase::Running {
            self.ui.message("Chat budget reached · wrapping up…", false);
        }
    }
    fn approval(&mut self, m: &str, id: &Value, p: &Value) {
        let active = self.active.id.is_some()
            && self.active.id.as_deref() == p["threadId"].as_str()
            && (self.active.turn.as_deref() == p["turnId"].as_str()
                || self.active.stop_id() == p["turnId"].as_str()
                || (m == "mcpServer/elicitation/request" && p["turnId"].is_null()))
            && self.active.turn.is_some();
        // The mobile client may own a different thread. Do not send a
        // competing decision on its behalf.
        if !active && self.ui.remote.connected() {
            return;
        }
        if m == "mcpServer/elicitation/request" {
            if !active
                || self.active.phase != Phase::Running
                || self.active.handoff.is_some()
                || !self.ui.questions.elicit(id, p)
            {
                self.server
                    .send(json!({"id":id,"result":elicitation::cancel()}));
            } else {
                Alert::Question.send(self);
            }
            return;
        }
        if m == "item/tool/requestUserInput" {
            if !active
                || self.active.phase != Phase::Running
                || self.active.handoff.is_some()
                || !self.ui.questions.ask(id, p)
            {
                self.server
                    .send(json!({"id":id,"result":questions::skip()}));
            } else {
                Alert::Question.send(self);
            }
            return;
        }
        if m == "item/tool/call" && p["tool"] == "native_browser" {
            let mut call = browser::Call::from(id, p);
            if !active
                || !self.ui.browser.is_active()
                || !self.active.browser_registered
                || self.active.phase != Phase::Running
            {
                self.server.send(call.reply(
                    false,
                    "Browser is off. Enable the globe in a new chat before sending.",
                ));
                return;
            }
            if self.active.reviews.has_browser() {
                self.server
                    .send(call.reply(false, "Wait for the pending browser decision."));
                return;
            }
            let reviewer = if self.active.incoming {
                server::Reviewer::Manual
            } else {
                self.ui.reviewer()
            };
            match self.active.browser.review(&mut call.args, reviewer) {
                Ok(Some(detail)) => {
                    let key = json!({"browser":call.args,"host":self.active.browser.context(),"target":detail,"thread":self.active.id});
                    let mut r =
                        Review::new(id, key, "Browser action", detail, Value::Null, Value::Null);
                    r.call = Some(call);
                    self.offer(r);
                }
                Ok(None) => self.active.browser.submit(call, &self.active.tx),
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
                let paths = self
                    .active
                    .changes
                    .get(string(&p["itemId"]))
                    .and_then(reviews::patch_summary);
                (
                    "Allow file changes?",
                    format!(
                        "{}\n{}\n{}",
                        reason,
                        paths.as_deref().unwrap_or_default(),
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
        if !active || self.active.phase != Phase::Running || yes.is_none() {
            self.server.send(json!({"id":id,"result":no}));
            return;
        }
        let key = reviews::key(m, p, self.active.changes.get(string(&p["itemId"])));
        let mut r = Review::new(id, key, heading, details, yes.unwrap(), no);
        r.reference = string(&p["itemId"]).to_owned();
        self.offer(r);
    }
    fn draw_reviews(&self) {
        self.refresh_approvals();
        // GTK must release the focused button before its ancestors are removed.
        if self.ui.approvals.focus_child().is_some() {
            self.ui.prompt.grab_focus();
        }
        self.active
            .reviews
            .render(&self.ui.approvals, &self.active.tx);
    }
    fn offer(&mut self, mut review: Review) {
        if self.blocked() && !self.active.incoming {
            self.answer(&mut review, false, false);
        } else if !self.active.incoming && self.active.reviews.consume(&review) {
            self.answer(&mut review, true, false);
        } else if self.active.reviews.deferred(&review) {
            self.answer(&mut review, false, true);
        } else {
            Alert::Approval.send(self);
            self.active.reviews.push(review, &self.active.tx);
            self.draw_reviews();
        }
    }
    fn answer(&mut self, r: &mut Review, allow: bool, delayed: bool) {
        let mut allow = allow && self.active.phase == Phase::Running;
        if allow
            && r.key["method"] == "item/fileChange/requestApproval"
            && self.active.changes.get(&r.reference) != Some(&r.key["patch"])
        {
            allow = false;
            self.ui.message(
                "The patch changed during review. Ask Codex to retry it.",
                true,
            );
        }
        if !delayed {
            self.decisions.manual(
                self.active.id.as_deref(),
                r,
                if allow { "Allowed" } else { "Declined" },
            );
            self.refresh_approvals();
        }
        if r.call.is_some() {
            if allow {
                if let Some(call) = r.call.take() {
                    self.active.browser.submit(call, &self.active.tx);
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
        let (Some(thread), Some(turn)) = (self.active.id.clone(), self.active.turn.clone()) else {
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
            self.active.reviews.push(r, &self.active.tx);
            self.ui.message(self.budget_notice(), true);
            return;
        }
        if self.active.incoming
            || !self.ready
            || !self.active.attached
            || self.active.id.is_none()
            || (r.call.is_some() && !self.ui.browser.is_active())
        {
            self.active.reviews.push(r, &self.active.tx);
            self.ui.message(
                "Retry needs the original chat, permissions and tools.",
                true,
            );
        } else if self.active.phase == Phase::Running {
            self.steer(Some(Box::new(r)));
        } else if self.active.phase == Phase::Idle {
            self.active.staged = r.notice();
            self.active.retrying = Some(r);
            self.active.phase = Phase::Starting;
            self.ui.message("Resuming with your approval…", false);
            self.start_turn();
        } else {
            self.active.reviews.push(r, &self.active.tx);
        }
    }
}
fn main() -> glib::ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--workspace-pty")
    {
        std::process::exit(
            console::pty::run()
                .unwrap_or_else(|e| {
                    eprintln!("Cannot start workspace terminal: {e}");
                    1
                })
                .into(),
        );
    }
    let app = gtk::Application::builder()
        .application_id("io.github.aridlin.CodexNative")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| modal::install());
    app.connect_activate(|app| {
        let (channel, mut rx) = mpsc::unbounded();
        let tx = Sender { channel, page: 0 };
        let ui = Ui::new(app, &tx);
        app_icon::mount(&ui.window);
        ui.window.present();
        updates::start(&ui.window);
        ui.prompt.grab_focus();
        let close = tx.clone();
        ui.window.connect_destroy(move |_| {
            emit(&close, Event::Close);
        });
        let window = ui.window.clone();
        let c = std::rc::Rc::new(std::cell::RefCell::new(Client::new(ui, tx)));
        // Flush first, before deciding whether quitting would lose anything.
        let guard = std::rc::Rc::downgrade(&c);
        c.borrow().ui.switcher.guard(&window, move || {
            let Some(client) = guard.upgrade() else {
                return true;
            };
            let Ok(mut client) = client.try_borrow_mut() else {
                return false;
            };
            client.flush_recovery();
            client.refresh_badges();
            true
        });
        // GTK may quit before the debounce timer or Event::Close is delivered.
        let weak = std::rc::Rc::downgrade(&c);
        window.connect_close_request(move |_| {
            if let Some(client) = weak.upgrade()
                && let Ok(mut client) = client.try_borrow_mut()
            {
                client.save_bookmark();
                client.close_tab_windows();
            }
            glib::Propagation::Proceed
        });
        glib::MainContext::default().spawn_local(async move {
            let mut last_frame = std::time::Instant::now();
            while let Some(e) = rx.next().await {
                if matches!(e, Event::Close) {
                    break;
                }
                c.borrow_mut().dispatch(e);
                if last_frame.elapsed() >= std::time::Duration::from_millis(6) {
                    glib::timeout_future(std::time::Duration::from_millis(1)).await;
                    last_frame = std::time::Instant::now();
                }
            }
        });
    });
    app.run()
}
