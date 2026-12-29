//! Independent of the official ChatGPT Remote preference. One Android phone per
//! signed-in desktop account + workspace. No remote listener on the laptop.
mod allowance;
mod commands;
mod delivery;
pub(crate) use commands::Messages;
pub(crate) use delivery::Delivery;
mod wire;

use crate::{
    Client, Event, Sender, emit,
    file_lock::{FileLock, read_private},
    press::{self, Style},
    ui::label,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, glib,
    prelude::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

pub enum Action {
    Open,
    Pair,
    Copy,
    Allow,
    Cancel,
    Pause,
    Forget,
    Close,
    Expire(u64),
    Status(u64, &'static str),
    Confirm(u64, String),
    Request(u64, Value, mpsc::SyncSender<Value>),
}
fn deliver(tx: &Sender, a: Action) {
    emit(tx, Event::Companion(a));
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Saved {
    channel: String,
    proof: String,
    enabled: bool,
    #[serde(skip)]
    invitation: String,
}
impl Saved {
    fn paired(&self) -> bool {
        wire::valid(&self.channel) && wire::valid(&self.proof)
    }
    fn write(&self, file: &Path) -> Result<(), ()> {
        if !self.paired() {
            return Err(());
        }
        save(file, &serde_json::to_vec(self).map_err(|_| ())?).map_err(|_| ())
    }
    fn read(path: &Path) -> Result<Self, ()> {
        let Some(data) = read_private(path, 1024).map_err(|_| ())? else {
            return Ok(Self::default());
        };
        let pair: Self = serde_json::from_slice(&data).map_err(|_| ())?;
        pair.paired().then_some(pair).ok_or(())
    }
}
fn save(path: &Path, data: &[u8]) -> Result<(), glib::Error> {
    glib::file_set_contents_full(
        path,
        data,
        glib::FileSetContentsFlags::CONSISTENT | glib::FileSetContentsFlags::DURABLE,
        0o600,
    )
}

pub struct Phone {
    pub button: gtk::Button,
    window: gtk::Window,
    state: gtk::Label,
    help: gtk::Label,
    image: gtk::Picture,
    pair: gtk::Button,
    copy: gtk::Button,
    allow: gtk::Button,
    cancel: gtk::Button,
    pause: gtk::Button,
    forget: gtk::Button,
    tx: Sender,
    account: Option<String>,
    dir: PathBuf,
    lock: Option<FileLock>,
    saved: Saved,
    epoch: u64,
    stop: Arc<wire::Stop>,
    link: String,
    candidate: String,
    until: Option<Instant>,
}
impl Drop for Phone {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Phone {
    pub fn new(parent: &gtk::Window, tx: &Sender) -> Self {
        let window = gtk::Window::builder()
            .title("Android companion")
            .transient_for(parent)
            .hide_on_close(true)
            .destroy_with_parent(true)
            .resizable(false)
            .default_width(430)
            .build();
        let body = gtk::Box::new(Vertical, 10);
        body.set_margin_top(16);
        body.set_margin_bottom(16);
        body.set_margin_start(18);
        body.set_margin_end(18);
        let key = |text: &str, style: Style, action: fn() -> Action| {
            let b = gtk::Button::new();
            press::key(&b, &label(text, "action"), style);
            let tx = tx.clone();
            b.connect_clicked(move |_| deliver(&tx, action()));
            b
        };
        let button = key("ANDROID   /   CODEX NATIVE    ›", Style::Key, || {
            Action::Open
        });
        body.append(&label("CODEX NATIVE   /   ANDROID", "section"));
        let state = label("Sign in to Codex first.", "title");
        let help = label("", "minor");
        help.set_max_width_chars(46);
        help.set_wrap(true);
        let image = gtk::Picture::new();
        image.set_content_fit(gtk::ContentFit::Contain);
        image.set_size_request(280, 280);
        image.set_can_shrink(true);
        body.append(&state);
        body.append(&help);
        body.append(&image);
        let row = gtk::Box::new(Horizontal, 6);
        let pair = key("PAIR PHONE", Style::Primary, || Action::Pair);
        let copy = key("COPY LINK", Style::Key, || Action::Copy);
        let allow = key("MATCH & PAIR", Style::Primary, || Action::Allow);
        let cancel = key("CANCEL", Style::Key, || Action::Cancel);
        let pause = key("PAUSE", Style::Key, || Action::Pause);
        let forget = key("FORGET", Style::Key, || Action::Forget);
        let close = key("CLOSE", Style::Key, || Action::Close);
        for b in [&close, &cancel, &copy, &allow, &forget, &pause, &pair] {
            row.append(b)
        }
        body.append(&row);
        window.set_child(Some(&body));
        let sender = tx.clone();
        window.connect_close_request(move |_| {
            deliver(&sender, Action::Close);
            glib::Propagation::Stop
        });
        let phone = Self {
            button,
            window,
            state,
            help,
            image,
            pair,
            copy,
            allow,
            cancel,
            pause,
            forget,
            tx: tx.clone(),
            account: None,
            dir: PathBuf::new(),
            lock: None,
            saved: Saved::default(),
            epoch: 0,
            stop: Default::default(),
            link: String::new(),
            candidate: String::new(),
            until: None,
        };
        phone.render();
        phone
    }

    fn render(&self) {
        let inviting = self.until.is_some();
        let verifying = !self.candidate.is_empty();
        let paired = self.saved.paired();
        self.pair
            .set_visible(self.lock.is_some() && !paired && !inviting);
        self.copy.set_visible(inviting && !verifying);
        self.cancel.set_visible(inviting);
        self.allow.set_visible(verifying);
        self.forget.set_visible(paired);
        self.pause.set_visible(paired);
        press::key(
            &self.pause,
            &label(
                if self.saved.enabled {
                    "PAUSE"
                } else {
                    "RESUME"
                },
                "action",
            ),
            Style::Key,
        );
        self.image
            .set_visible(inviting && !verifying && self.image.paintable().is_some());
        self.help.set_text(if verifying {
            "Check that the six digits match on your phone. Pairing grants access to Codex conversations, files and tools until you forget this phone."
        }else if inviting{
            "Scan with your phone camera or paste the link in Codex Native. Keep this panel open. The invitation expires in five minutes."
        }else if paired{
            "Paired across restarts. Pause keeps the pairing. Forget removes access. Keep Codex Native open on this computer to connect."
        }else{
            "Pair your own Android phone to access Codex chats, files and tools. One phone per account and workspace. Only the two devices can read the connection."
        });
    }

    fn halt(&mut self) {
        self.epoch += 1;
        self.stop.cancel();
        self.stop = Arc::default();
        self.until = None;
        self.candidate.clear();
        self.link.clear();
        self.image.set_paintable(None::<&gdk::Paintable>);
        if !self.saved.paired() {
            self.saved = Saved::default();
        }
    }
    pub fn account(&mut self, key: Option<String>) {
        if self.account == key && self.lock.is_some() {
            return;
        }
        self.halt();
        self.lock = None;
        self.saved = Saved::default();
        self.account = key.clone();
        self.state.set_text("Sign in to Codex first.");
        if let Some(key) = key {
            let root = glib::user_config_dir().join("codex-native/companion");
            self.dir = root.join(key);
            let file = self.dir.join("pair.json");
            if !root.join("host.env").is_file() {
                self.state.set_text("Relay setup required");
            } else if let Ok(lock) = FileLock::private_parent(&file) {
                if let Ok(saved) = Saved::read(&file) {
                    self.lock = Some(lock);
                    self.saved = saved;
                    self.restart();
                } else {
                    self.state.set_text("Cannot read saved pairing")
                }
            } else {
                self.state.set_text("Check permissions or another window")
            }
        }
        self.render();
    }
    fn restart(&mut self) {
        self.halt();
        if self.saved.paired() && self.saved.enabled {
            if self.start(false).is_err() {
                self.state.set_text("Check laptop key and relay settings")
            }
        } else if self.saved.paired() {
            self.state.set_text("Paired · access paused")
        } else {
            self.state.set_text("Ready to pair")
        }
        self.render();
    }
    fn start(&mut self, invite: bool) -> Result<(), ()> {
        let cert = wire::certificate(&self.dir, invite).map_err(|_| ())?;
        let pin = wire::hash(&cert);
        let identity = wire::Identity::load(&self.dir, cert).map_err(|_| ())?;
        if invite {
            let channel = wire::random().map_err(|_| ())?;
            let secret = wire::random().map_err(|_| ())?;
            self.saved = Saved {
                channel: channel.clone(),
                invitation: wire::hash(secret.as_bytes()),
                ..Default::default()
            };
            self.link = format!("codexnative://pair/{channel}/{pin}/{secret}");
            let texture = crate::remote::qr_link(&self.link)
                .and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok());
            self.image.set_paintable(texture.as_ref());
            let lifetime = Duration::from_secs(300);
            self.until = Some(Instant::now() + lifetime);
            let tx = self.tx.clone();
            let epoch = self.epoch;
            glib::timeout_add_local_once(lifetime, move || deliver(&tx, Action::Expire(epoch)));
        }
        self.state.set_text("Connecting to relay…");
        wire::Worker {
            identity,
            pair: self.saved.clone(),
            stop: self.stop.clone(),
            tx: self.tx.clone(),
            epoch: self.epoch,
        }
        .start();
        Ok(())
    }
    fn live(&self) -> bool {
        self.until.is_some_and(|t| Instant::now() < t) && self.window.is_visible()
    }
    fn action(&mut self, action: Action) {
        match action {
            Action::Open => {
                if self.lock.is_none() {
                    self.account(self.account.clone())
                }
                self.window.present()
            }
            Action::Close => {
                if self.until.is_some() {
                    self.restart()
                }
                self.window.set_visible(false)
            }
            Action::Pair if self.lock.is_some() && !self.saved.paired() && self.until.is_none() => {
                self.halt();
                if self.start(true).is_err() {
                    self.state.set_text("Check OpenSSL and relay settings")
                }
            }
            Action::Copy if self.live() && self.candidate.is_empty() => {
                self.window.clipboard().set_text(&self.link)
            }
            Action::Confirm(epoch, proof)
                if self.epoch == epoch
                    && self.live()
                    && self.candidate.is_empty()
                    && wire::valid(&proof) =>
            {
                let code =
                    (u32::from_str_radix(&proof[..8], 16).unwrap() & 0x7fff_ffff) % 1_000_000;
                self.state
                    .set_text(&format!("Match on phone   /   {code:06}"));
                self.candidate = proof;
            }
            Action::Allow if self.live() && wire::valid(&self.candidate) => {
                let saved = Saved {
                    channel: self.saved.channel.clone(),
                    proof: self.candidate.clone(),
                    enabled: true,
                    ..Default::default()
                };
                self.change(saved)
            }
            Action::Cancel if self.until.is_some() => self.restart(),
            Action::Expire(epoch) if self.epoch == epoch && self.until.is_some() => self.restart(),
            Action::Pause if self.saved.paired() => self.change(Saved {
                enabled: !self.saved.enabled,
                ..self.saved.clone()
            }),
            Action::Forget if self.saved.paired() => {
                self.halt();
                if std::fs::remove_file(self.dir.join("pair.json")).is_ok() {
                    self.saved = Saved::default();
                    self.restart();
                } else {
                    self.state.set_text("Stopped · could not erase pairing")
                }
            }
            Action::Status(epoch, text) if self.epoch == epoch && self.candidate.is_empty() => {
                self.state.set_text(text);
                return;
            }
            _ => return,
        }
        self.render()
    }
    fn change(&mut self, saved: Saved) {
        self.halt();
        if saved.write(&self.dir.join("pair.json")).is_ok() {
            self.saved = saved;
            self.restart()
        } else {
            self.state.set_text("Stopped · could not save change")
        }
    }
}

impl Client {
    pub fn phone_event(&mut self, action: Action) {
        if let Action::Request(epoch, request, response) = action {
            let phone = &self.ui.remote.phone;
            if epoch != phone.epoch
                || !phone.saved.enabled
                || !phone.saved.paired()
                || !self.ready
                || crate::remote::account_key(&self.identity) != phone.account
            {
                return;
            }
            let mut out = if request["op"] == "alerts" {
                json!({})
            } else {
                self.phone_request(&request)
                    .unwrap_or_else(|error| json!({"error":error}))
            };
            if matches!(request["op"].as_str(), Some("state" | "alerts"))
                && let Some(since) = request["since"].as_str()
            {
                out["alerts"] = self.active.receipts.alerts.phone_since(since);
            }
            let _ = response.send(out);
        } else {
            self.ui.remote.phone.action(action)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_phone_survives_pause_but_invitation_does_not() {
        let dir = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let file = dir.join("pair.json");
        let _lock = FileLock::private_parent(&file).unwrap();
        let mut pair = Saved {
            channel: wire::random().unwrap(),
            invitation: wire::random().unwrap(),
            ..Default::default()
        };
        assert!(pair.write(&file).is_err());
        let token = wire::random().unwrap();
        pair.proof = wire::hash(token.as_bytes());
        for enabled in [true, false, true] {
            pair.enabled = enabled;
            pair.write(&file).unwrap();
            let raw = std::fs::read_to_string(&file).unwrap();
            assert!(!raw.contains(&token) && !raw.contains(&pair.invitation));
            let loaded = Saved::read(&file).unwrap();
            assert_eq!(loaded.enabled, enabled);
            assert!(loaded.invitation.is_empty());
            assert_eq!(loaded.proof, pair.proof);
            assert_eq!(loaded.channel, pair.channel);
        }
        std::fs::remove_file(&file).unwrap();
        assert!(!Saved::read(&file).unwrap().paired());
        std::fs::remove_dir(&dir).unwrap();
    }
}
