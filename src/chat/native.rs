//! Native ChatGPT transport. Registration is supplied by the distributor at
//! build time. Never read an account, identity or destination from a project.
use super::{Action, Input};
use crate::{
    Client, Event, Sender, emit, inbox,
    transcript::{items, string},
};
use gtk::{gio, glib, prelude::*};
use native_chat::{Client as Transport, Error, Login, Message, Page, Thread, Turn};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

mod direct;
mod history;
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Preference {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}
mod streaming;
use direct::Direct;
pub use streaming::Partial;
const REGISTRATION: Option<&str> = option_env!("CODEX_NATIVE_CHAT_REGISTRATION");
pub fn registered() -> bool {
    REGISTRATION.is_some()
}
struct Registration {
    data: Value,
    host: String,
    issuer: String,
}
impl Registration {
    fn parse(settings: &str) -> Result<Self, Error> {
        let data: Value = serde_json::from_str(settings).map_err(|_| Error::InvalidInput)?;
        let host = |field: &str| -> Result<String, Error> {
            let raw = string(&data[field]);
            let (scheme, url) = raw.split_once("://").ok_or(Error::InvalidInput)?;
            let domain = url.split('/').next().unwrap_or_default();
            if domain.is_empty()
                || !domain
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
                || raw.contains(['?', '#', '@', '\\'])
                || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(Error::InvalidInput);
            }
            if scheme != "https"
                && !(cfg!(debug_assertions) && scheme == "http" && domain.starts_with("127.0.0.1:"))
            {
                return Err(Error::InvalidInput);
            }
            Ok(domain.into())
        };
        let service = host("service")?;
        let issuer = host("authorize")?;
        if issuer != host("token")?
            || string(&data["client_id"]).is_empty()
            || data.get("client_secret").is_some()
            || !data["scopes"].is_array()
            || items(&data["scopes"]).iter().any(|s| string(s).is_empty())
        {
            return Err(Error::InvalidInput);
        }
        Ok(Self {
            data,
            host: service,
            issuer,
        })
    }
    fn start(&self) -> Result<Login, Error> {
        let d = &self.data;
        Login::begin(
            string(&d["service"]),
            string(&d["authorize"]),
            string(&d["token"]),
            string(&d["client_id"]),
            &items(&d["scopes"]).iter().map(string).collect::<Vec<_>>(),
        )
    }
}
#[derive(Default)]
pub struct Account {
    epoch: u64,
    client: Option<Arc<Transport>>,
    direct: Option<Direct>,
    login: Option<Arc<AtomicBool>>,
    pub next: Option<u32>,
    listing: bool,
    resume: Option<(u64, String)>,
    sending: HashSet<u64>,
}
impl Account {
    pub fn connected(&self) -> bool {
        self.client.is_some() || self.using_plan()
    }
    pub fn signing_in(&self) -> bool {
        self.login.is_some()
    }
    pub fn sending(&self) -> bool {
        !self.sending.is_empty()
    }
    pub fn close(&mut self) {
        if let Some(flag) = self.login.take() {
            flag.store(false, Ordering::Release)
        }
        self.client = None;
        self.direct = None;
        self.epoch = self.epoch.wrapping_add(1);
        self.next = None;
        self.listing = false;
        self.resume = None;
        self.sending.clear();
    }
}
impl Drop for Account {
    fn drop(&mut self) {
        self.close()
    }
}

pub enum Reply {
    StartPlan(u64, u64, Box<direct::Choice>),
    Forgotten(u64, Result<(), Error>),
    RemoveLocal(u64, String, String),
    ApplyModel(u64, u64, Preference, bool),
    Profile(u64, u64, Box<direct::profile::Edit>),
    Plan(u64, Box<Result<Direct, Error>>),
    Restored(u64, Box<Result<Direct, Error>>),
    RevokeFailed(u64, Error),
    Accept(u64, u64),
    Login(u64, Result<Arc<Transport>, Error>),
    Open(u64, u64, Result<Thread, Error>),
    Delta(u64, u64, Message),
    Append(u64, u64),
    PlanDone(u64, u64, Result<String, Error>),
    Done(u64, u64, Result<(String, Vec<Message>), Error>),
}
fn deliver(tx: &Sender, r: Reply) {
    emit(tx, Event::Chat(Input::Native(Box::new(r))))
}

pub struct Stream {
    choice: Preference,
    prompt: String,
    files: Vec<String>,
    active: Arc<AtomicBool>,
    messages: Vec<Message>,
    pending: Option<streaming::Pending>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}
fn text(m: &Message) -> Value {
    json!({"role":m.role,"text":m.text.replace('\0',"�")})
}
fn store(messages: &mut Vec<Message>, msg: Message) {
    if let Some(prior) = messages.iter_mut().find(|m| m.id == msg.id) {
        *prior = msg
    } else {
        messages.push(msg)
    }
}
impl Client {
    pub fn is_chat_signed(&self) -> bool {
        self.native.connected() || self.web.signed
    }
    pub fn native_more(&self) -> bool {
        self.native.next.is_some()
            && self.inbox.scope.is_none()
            && !self.inbox.archived
            && matches!(
                self.inbox.filter,
                inbox::Filter::All | inbox::Filter::ChatGpt
            )
    }
    pub fn native_list(&mut self, offset: u32) {
        let Some(client) = self.native.client.clone() else {
            return;
        };
        if self.native.listing {
            return;
        }
        self.native.listing = true;
        let epoch = self.native.epoch;
        let tx = self.active.tx.clone();
        std::thread::spawn(move || {
            emit(
                &tx,
                Event::NativeList(epoch, offset, client.list(offset, 40)),
            );
        });
    }
    pub fn native_list_reply(&mut self, epoch: u64, offset: u32, data: Result<Page, Error>) {
        if self.native.epoch != epoch || !self.native.listing {
            return;
        }
        self.native.listing = false;
        match data {
            Ok(page) => {
                if offset == 0 {
                    self.inbox.site.clear()
                }
                for row in page.rows {
                    if inbox::valid_id(&row.id)
                        && !self.inbox.site.iter().any(|r| r["id"] == row.id)
                    {
                        self.inbox.site.push(json!({"id":row.id,"name":row.title.replace('\0',"�"),"updatedAt":row.updated_at}));
                    }
                }
                self.native.next = page.next;
                self.render_list();
                if let Some((owner, id)) = self.native.resume.take() {
                    if self.inbox.site.iter().any(|r| r["id"] == id) {
                        let load = |c: &mut Client| {
                            if c.web.active && c.web.id.as_deref() == Some(&id) && !c.web.loaded {
                                c.native_open();
                                c.web_sync();
                            }
                        };
                        if owner == self.active.tx.page {
                            load(self)
                        } else {
                            self.with_hidden(owner, load)
                        }
                    } else if self.native.next.is_some() {
                        self.native.resume = Some((owner, id))
                    }
                }
            }
            Err(error) => self.native_error(error),
        }
    }
    fn native_error(&mut self, error: Error) {
        if matches!(
            error,
            Error::Login | Error::Expired | Error::Keyring | Error::Status(401)
        ) {
            self.native.close();
            self.clear_chat_copies();
            self.ui.message(
                "Sign in again to continue. Check the conversation before retrying.",
                true,
            );
        } else {
            self.ui.message(&error.to_string(), true)
        }
    }
    pub fn native_connect(&mut self) {
        if !self.web.active || self.web.pending.is_some() || self.native.signing_in() {
            return;
        }
        if self.native.connected() {
            if self.web.id.is_some() {
                self.native_open()
            } else {
                self.native_list(0)
            }
            return;
        }
        let Ok(reg) = Registration::parse(REGISTRATION.unwrap_or_default()) else {
            self.ui
                .message("This build has an invalid native chat registration.", true);
            return;
        };
        let tx = self.active.tx.clone();
        let serial = self.web.serial;
        let epoch = self.native.epoch;
        let dialog=gtk::AlertDialog::builder()
            .message("Sign in for native chat?")
            .detail(format!("Sign in at {}. Conversation requests go to {}. You can close the browser after signing in. Reconnecting clears offline copies.",reg.issuer,reg.host))
            .buttons(["Cancel","Sign in"]).cancel_button(0).default_button(0).build();
        dialog.choose(Some(&self.ui.window), gio::Cancellable::NONE, move |r| {
            if matches!(r, Ok(1)) {
                deliver(&tx, Reply::Accept(epoch, serial))
            }
        });
    }
    fn start_native_login(&mut self) {
        let Ok(login) =
            Registration::parse(REGISTRATION.unwrap_or_default()).and_then(|r| r.start())
        else {
            self.ui.message("Could not start native sign-in.", true);
            return;
        };
        if gio::AppInfo::launch_default_for_uri(login.url(), None::<&gio::AppLaunchContext>)
            .is_err()
        {
            self.ui.message("Could not open the sign-in page.", true);
            return;
        }
        self.clear_chat_copies();
        self.native.close();
        let epoch = self.native.epoch;
        let flag = Arc::new(AtomicBool::new(true));
        self.native.login = Some(flag.clone());
        self.web.serial += 1;
        self.web.pending = Some(Action::Connect);
        self.ui.message(
            "Finish signing in in your browser. The connection will open automatically.",
            false,
        );
        let tx = self.active.tx.clone();
        std::thread::spawn(move || {
            let result = login.finish_while(Duration::from_secs(180), || {
                flag.load(Ordering::Acquire) && !tx.is_closed()
            });
            if flag.load(Ordering::Acquire) {
                deliver(&tx, Reply::Login(epoch, result.map(Arc::new)))
            }
        });
    }
    pub fn native_disconnect(&mut self, offline: bool) {
        if self.native.sending() {
            self.ui
                .message("Wait for the current replies before disconnecting.", false);
            return;
        }
        if self.native.signing_in() && !registered() {
            self.native.close();
            self.web.disconnect();
            self.tasks.sync_chat_controls = true;
            self.ui
                .message("Sign-in cancelled. Your draft is unchanged.", false);
            return;
        }
        if let Some(direct) = self.native.direct.take() {
            direct.stop_auto_connect();
            let tx = self.active.tx.clone();
            let epoch = self.native.epoch.wrapping_add(1);
            std::thread::spawn(move || {
                if let Err(error) = direct.transport.sign_out() {
                    deliver(&tx, Reply::RevokeFailed(epoch, error))
                }
            });
        }
        self.native.close();
        self.web.disconnect();
        if offline {
            self.tasks.refresh_chat_cache = true;
            self.ui.message(
                "Offline · Loaded messages stay in memory until you reconnect or quit.",
                false,
            );
        } else {
            self.clear_chat_copies();
            self.ui
                .message("Disconnected and cleared the native chat session.", false);
        }
    }
    pub fn native_open(&mut self) {
        if let Some(direct) = &self.native.direct {
            self.web.parent = self
                .web
                .id
                .as_ref()
                .and_then(|id| direct.parents.get(id))
                .cloned();
            self.web.loaded = self.web.parent.is_some();
            self.web.plan_choice.take();
            if !self.web.loaded {
                self.ui.message("Personal history is separate. Start a new local chat or disconnect and use the website.",false);
            }
            return;
        }
        let (Some(client), Some(id)) = (self.native.client.clone(), self.web.id.clone()) else {
            return;
        };
        if self.web.pending.is_some() {
            return;
        }
        // A title from an unrelated desktop account or import is local only.
        if !self.inbox.site.iter().any(|r| r["id"] == id) && !self.inbox.live.contains_key(&id) {
            self.ui.message(
                "This chat is not in the signed-in history. Load more conversations first.",
                false,
            );
            return;
        }
        self.web.loaded = false;
        self.web.parent = None;
        self.web.pending = Some(Action::Open);
        self.web.serial += 1;
        let (tx, epoch, n) = (self.active.tx.clone(), self.native.epoch, self.web.serial);
        std::thread::spawn(move || deliver(&tx, Reply::Open(epoch, n, client.open(&id))));
    }
    pub fn native_send(&mut self, prompt: String) {
        let client = self.native.client.clone();
        let direct = match &self.native.direct {
            Some(d) => match d.profile.snapshot() {
                Ok(notes) => Some((d.transport.clone(), notes)),
                Err(msg) => {
                    self.ui.message(msg, true);
                    return;
                }
            },
            None => None,
        };
        let mut history = Vec::new();
        let mut choice = Preference {
            model: "auto".into(),
            effort: None,
        };
        if direct.is_some() {
            if let Some(id) = &self.web.id {
                let Some(prior) = self.plan_history(id) else {
                    self.ui
                        .message("Open a chat from this local session to continue.", true);
                    return;
                };
                history = prior;
            }
            let Some(active) = self.plan_selection() else {
                return;
            };
            choice = active;
        } else if client.is_none() {
            return;
        }
        if self.web.pending.is_some()
            || !self.ui.attachments.validate()
            || direct.is_none() && !self.ui.attachments.is_empty()
            || prompt.trim().is_empty()
        {
            return;
        }
        let uploads = if direct.is_some() {
            match self.ui.attachments.uploads() {
                Ok(files) => files,
                Err(error) => {
                    self.ui.message(error, true);
                    return;
                }
            }
        } else {
            Vec::new()
        };
        let files: Vec<_> = uploads.iter().map(|u| u.name().to_owned()).collect();
        let conversation = self.web.id.clone();
        let parent = match (&conversation, self.web.parent.clone()) {
            (Some(_), None) => {
                self.ui
                    .message("Refresh this conversation before sending.", true);
                return;
            }
            (Some(_), Some(p)) => p,
            (None, _) => glib::uuid_string_random().to_string(),
        };
        let id = glib::uuid_string_random().to_string();
        self.native.sending.insert(self.active.tx.page);
        self.web.serial += 1;
        self.web.pending = Some(Action::Send);
        self.tasks.sync_chat_controls = true;
        let active = Arc::new(AtomicBool::new(true));
        let pending = direct.as_ref().map(|_| streaming::Pending::default());
        let messages = if pending.is_some() {
            vec![Message {
                id: format!("reply-{id}"),
                role: "assistant".into(),
                text: String::new(),
            }]
        } else {
            vec![]
        };
        self.web.partial = None;
        self.web.streaming = Some(Stream {
            choice: choice.clone(),
            prompt: prompt.clone(),
            files: files.clone(),
            active: active.clone(),
            messages,
            pending: pending.clone(),
        });
        if conversation.is_none() {
            let first = prompt.trim().lines().next().unwrap_or_default();
            self.ui
                .title
                .set_text(&first.chars().take(64).collect::<String>());
        }
        self.ui.prompt.buffer().set_text("");
        self.ui.show_chat(true);
        self.active.log.user_with_files(&prompt, &files);
        self.ui.bottom();
        self.ui.message("", false);
        let (tx, epoch, n) = (self.active.tx.clone(), self.native.epoch, self.web.serial);
        std::thread::spawn(move || {
            let turn = Turn {
                conversation: conversation.as_deref(),
                parent: &parent,
                id: &id,
                model: &choice.model,
                text: &prompt,
            };
            if let (Some((plan, notes)), Some(buf)) = (direct, pending) {
                let running = || !tx.is_closed() && active.load(Ordering::Acquire);
                let response = uploads
                    .into_iter()
                    .map(|u| {
                        if running() {
                            u.for_plan()
                        } else {
                            Err(Error::Cancelled)
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .and_then(|files| {
                        plan.send(
                            turn,
                            &history,
                            files,
                            notes.options(choice.effort.as_deref()),
                            running,
                            |delta| buf.receive(&tx, epoch, n, delta),
                        )
                    });
                if running() {
                    deliver(&tx, Reply::PlanDone(epoch, n, response));
                }
                return;
            }
            let mut messages = Vec::<Message>::new();
            let mut shown = None::<Instant>;
            let mut size = 0usize;
            let receive = |m: &Message| {
                if tx.is_closed() || !active.load(Ordering::Acquire) {
                    return false;
                }
                let previous = messages.iter_mut().find(|p| p.id == m.id);
                if let Some(old) = previous {
                    size = size.saturating_sub(old.text.len());
                    old.text.clone_from(&m.text);
                } else {
                    messages.push(m.clone())
                }
                size = size.saturating_add(m.text.len());
                if messages.len() > 128 || size > 8 * 1024 * 1024 {
                    return false;
                }
                if shown.is_none_or(|t| t.elapsed() >= Duration::from_millis(32)) {
                    deliver(&tx, Reply::Delta(epoch, n, m.clone()));
                    shown = Some(Instant::now());
                }
                true
            };
            let response = if let Some(client) = client {
                client.send(turn, receive)
            } else {
                Err(Error::Login)
            };
            deliver(
                &tx,
                Reply::Done(epoch, n, response.map(|id| (id, messages))),
            );
        });
    }
    fn native_delta(&mut self, m: Message) {
        let Some(stream) = self.web.streaming.as_mut() else {
            return;
        };
        let previous = stream
            .messages
            .iter()
            .find(|p| p.id == m.id)
            .map(|p| p.text.as_str())
            .unwrap_or_default();
        if let Some(part) = m.text.strip_prefix(previous) {
            self.active.log.delta(&m.id, part);
            store(&mut stream.messages, m);
        } else {
            // A replacement may shorten the answer or revise earlier text.
            store(&mut stream.messages, m);
            let snapshots = std::mem::take(&mut stream.messages);
            let prompt = stream.prompt.clone();
            let files = stream.files.clone();
            self.web_render(true);
            self.active.log.user_with_files(&prompt, &files);
            for msg in &snapshots {
                self.active.log.delta(&msg.id, &msg.text)
            }
            self.web.streaming.as_mut().unwrap().messages = snapshots;
        }
    }
    pub fn discard_native_response(&mut self) {
        if let Some(partial) = self.web.streaming.take() {
            // A selected live label may own the keyboard focus. Move it before
            // removing its row so GTK never tries to focus a retired label.
            if self.foreground
                && GtkWindowExt::focus(&self.ui.window)
                    .is_some_and(|w| w.is_ancestor(&self.ui.transcript))
            {
                self.ui.prompt.grab_focus();
            }
            self.ui.prompt.buffer().set_text(&partial.prompt);
            self.ui.recall.reset();
            self.web_render(false);
            if self.web.id.is_none() {
                self.ui.show_chat(false);
                self.ui.title.set_text("New chat");
            }
        }
    }
    pub fn stop_native_stream(&mut self) {
        self.web.serial += 1;
        self.native.sending.remove(&self.active.tx.page);
        self.tasks.sync_chat_controls = true;
        self.web.pending = None;
        if !self.native.using_plan() {
            self.web.parent = None;
            self.web.loaded = false;
        }
        self.keep_partial(true);
        self.discard_native_response();
        self.ui.message(if self.web.partial.is_some(){"Stopped · Partial reply available. The service may still finish."}else{"Stopped receiving. The service may finish the request. Check history before resending."},false);
    }
    fn native_done(&mut self, n: u64, result: Result<(String, Vec<Message>), Error>) {
        self.native.sending.remove(&self.active.tx.page);
        self.tasks.sync_chat_controls = true;
        let (id, answers) = match result {
            Ok((id, replies)) if inbox::valid_id(&id) && !replies.is_empty() => (id, replies),
            other => {
                self.web.pending = None;
                if !self.native.using_plan() {
                    self.web.loaded = false;
                    self.web.parent = None;
                }
                self.keep_partial(false);
                self.discard_native_response();
                let error = other.err().unwrap_or(Error::Incomplete);
                if self.web.partial.is_some() && matches!(error, Error::Incomplete | Error::Network)
                {
                    self.ui.message(
                        "Reply interrupted · Draft restored. Open Partial reply to copy the text.",
                        true,
                    )
                } else if self.native.using_plan() && matches!(error, Error::Status(429)) {
                    self.ui.message(
                        "ChatGPT limit reached. See Manage usage before retrying. Draft kept.",
                        true,
                    )
                } else {
                    self.native_error(error)
                }
                return;
            }
        };
        let mut messages = Vec::new();
        if self.web.id.is_some()
            && let Some(old) = self.inbox.live.get(&id)
        {
            messages.extend(items(&old["messages"]).iter().cloned());
        }
        let Some(stream) = self.web.streaming.take() else {
            return;
        };
        let prompt = &stream.prompt;
        let name = if self.web.id.is_none() {
            prompt.clone()
        } else {
            self.ui.title.text().to_string()
        };
        let mut request = json!({"role":"user","text":prompt});
        if !stream.files.is_empty() {
            request["files"] = json!(&stream.files);
        }
        messages.push(request);
        messages.extend(answers.iter().map(text));
        self.web.parent = answers.last().map(|m| m.id.clone());
        if let (Some(d), Some(p)) = (&mut self.native.direct, &self.web.parent) {
            d.parents.insert(id.clone(), p.clone());
            d.models.insert(id.clone(), stream.choice.clone());
        }
        self.web_reply(
            n,
            Action::Send,
            json!({"ok":true,"id":id,"messages":messages,"name":name}),
        );
        if let Some(direct) = self.native.direct.as_mut()
            && let Some(storage) = &mut direct.loaded.storage
            && let (Some(parent), Some(model), Some(row)) = (
                direct.parents.get(&id),
                direct.models.get(&id),
                self.inbox.live.get(&id),
            )
            && storage.save(&id, parent, model, row).is_none()
        {
            self.ui.message(history::UNSAVED, true);
        }
    }
    pub fn native_reply(&mut self, r: Reply) {
        let epoch = self.native.epoch;
        let current = self.web.serial;
        match r {
            Reply::StartPlan(e,n,choice) if epoch==e && current==n=>self.start_plan(*choice),
            Reply::Forgotten(e,result) if epoch==e=> {
                self.native.login=None;
                self.web.pending=None;
                self.tasks.sync_chat_controls=true;
                match result{
                    Ok(())=>self.ui.message("Signed out. Saved chats are unchanged.",false),
                    Err(Error::Busy)=>self.ui.message(&Error::Busy.to_string(),true),
                    Err(_)=>self.ui.message("Could not confirm full removal. Check your keyring and disconnect in ChatGPT settings.",true),
                }
            },
            Reply::Profile(e,n,edit) if epoch==e && current==n=>self.apply_profile(*edit),
            Reply::ApplyModel(e,n,preference,save) if epoch==e && current==n=>self.apply_plan_model(preference,save),
            Reply::RemoveLocal(e,id,parent) if e==epoch=>self.remove_local(&id,&parent),
            Reply::Plan(e,result) if epoch==e && self.web.pending==Some(Action::Connect)=>self.plan_ready(*result,false),
            Reply::Restored(e,result) if epoch==e && self.native.signing_in()=>self.plan_ready(*result,true),
            Reply::RevokeFailed(e,Error::Keyring) if epoch==e=>self.ui.message("Check your keyring and disconnect in ChatGPT settings. Removal unconfirmed.",true),
            Reply::RevokeFailed(e,_) if epoch==e=>self.ui.message("Signed out locally. Remote revocation unconfirmed. Disconnect in ChatGPT settings.",true),
            Reply::Accept(e, n)
                if epoch == e
                    && current == n
                    && self.web.active
                    && self.web.pending.is_none()
                    && !self.native.signing_in()
                    && !self.native.connected() =>
            {
                self.start_native_login()
            }
            Reply::Login(e, result) if epoch == e && self.web.pending == Some(Action::Connect) => {
                self.native.login = None;
                self.web.pending = None;
                self.tasks.sync_chat_controls = true;
                match result {
                    Ok(client) => {
                        self.native.client = Some(client);
                        self.native.resume =
                            self.web.id.clone().map(|id| (self.active.tx.page, id));
                        self.ui
                            .message("Connected · You can close the sign-in tab.", false);
                        self.native_list(0);
                        self.tasks.refresh_chat_cache = true;
                    }
                    Err(e) => self.native_error(e),
                }
            }
            Reply::Open(e, n, result)
                if epoch == e && current == n && self.web.pending == Some(Action::Open) =>
            {
                match result {
                    Ok(thread) => {
                        self.web.parent = Some(thread.current);
                        let messages = thread.messages.iter().map(text).collect::<Vec<_>>();
                        self.web_reply(
                            n,
                            Action::Open,
                            json!({"id":thread.id,"ok":true,"messages":messages}),
                        );
                    }
                    Err(e) => {
                        self.web.pending = None;
                        self.native_error(e)
                    }
                }
            }
            Reply::Append(e,n) if epoch==e && current==n && self.web.pending==Some(Action::Send)=>self.append_plan(),
            Reply::PlanDone(e,n,result) if epoch==e && current==n && self.web.pending==Some(Action::Send)=>self.finish_plan(n,result),
            Reply::Delta(e, n, msg)
                if epoch == e && current == n && self.web.pending == Some(Action::Send) =>
            {
                self.native_delta(msg)
            }
            Reply::Done(e, n, result)
                if epoch == e && current == n && self.web.pending == Some(Action::Send) =>
            {
                self.native_done(n, result)
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_is_unambiguous_and_has_no_secrets() {
        let mut settings = json!({"service":"https://service.invalid/v1","authorize":"https://issuer.invalid/authorize","token":"https://issuer.invalid/token","client_id":"demo","scopes":["chat"]});
        let registration = Registration::parse(&settings.to_string()).unwrap();
        assert_eq!(registration.host, "service.invalid");
        for bad in [
            "http://issuer.invalid/token",
            "https://unrelated.invalid/token",
            "https://user@issuer.invalid/token",
            "https://issuer.invalid/#bad",
        ] {
            settings["token"] = json!(bad);
            assert!(Registration::parse(&settings.to_string()).is_err())
        }
        settings["token"] = json!("https://issuer.invalid/token");
        settings["client_secret"] = json!("disabled");
        assert!(Registration::parse(&settings.to_string()).is_err());
    }
    #[test]
    fn disconnect_retires_login_and_paging() {
        let flag = Arc::new(AtomicBool::new(true));
        let mut account = Account::default();
        account.login = Some(flag.clone());
        account.next = Some(40);
        account.close();
        assert!(!flag.load(Ordering::Acquire));
        assert!(account.next.is_none());
        assert_eq!(account.epoch, 1);
    }
}
