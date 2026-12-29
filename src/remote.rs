// The bundled app server owns ChatGPT Remote. The separate Android companion
// handles its own outbound connection and durable pairing in companion.rs.
mod devices;

use crate::{
    Event, Sender, emit,
    press::{self, Style},
    ui::label,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    fs,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub enum Action {
    Read,
    Open,
    Close,
    Switch(u64, bool),
    Retry(u64),
    Start(u64),
    Clear,
    Pair,
    Code,
    Qr,
    Image(u64, Option<Vec<u8>>),
    Tick(u64),
    Devices,
    DismissDevices,
    Device(u64, devices::Step),
}

#[derive(Clone, Copy)]
pub enum Request {
    Read(u64),
    Switch(u64),
    Pair(u64),
    Claimed(u64),
    Devices(u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Host {
    Unknown,
    Disabled,
    Connecting,
    Connected,
    Error,
    Offline,
}

// Never use a workspace ID alone (other users can share that workspace), a
// user ID alone (another workspace), or an email as a fallback.
pub(crate) fn account_key(account: &Value) -> Option<String> {
    if account["account"]["type"] != "chatgpt" {
        return None;
    }
    let user = account["userId"].as_str()?.trim();
    let workspace = account["workspaceRouting"]["chatgptAccountId"]
        .as_str()?
        .trim();
    if user.is_empty() || workspace.is_empty() {
        return None;
    }
    let record = json!([user, workspace]).to_string();
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, record.as_bytes())
        .map(|s| s.to_string())
}

#[derive(Default)]
struct Preference {
    file: Option<PathBuf>,
    enabled: bool,
    // Exactly one attempt per account activation. The app server handles retries.
    armed: bool,
}

impl Preference {
    fn read(root: &Path, account: &Value) -> Self {
        let file = account_key(account).map(|key| root.join(format!("{key}.json")));
        let enabled = file
            .as_ref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<bool>(&bytes).ok())
            .unwrap_or(false);
        Self {
            file,
            enabled,
            armed: enabled,
        }
    }
    fn set(&mut self, enabled: bool) -> Result<(), ()> {
        self.armed = false;
        if let Some(file) = &self.file {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(file.parent().ok_or(())?)
                .map_err(|_| ())?;
            glib::file_set_contents_full(
                file,
                if enabled { b"true" } else { b"false" },
                glib::FileSetContentsFlags::CONSISTENT,
                0o600,
            )
            .map_err(|_| ())?;
        }
        self.enabled = enabled;
        Ok(())
    }
    fn start_once(&mut self, host: Host) -> bool {
        if matches!(host, Host::Unknown | Host::Offline) {
            return false;
        }
        std::mem::take(&mut self.armed) && self.enabled && host == Host::Disabled
    }
}

fn switch_params(enable: bool) -> (&'static str, Value) {
    (
        if enable {
            "remoteControl/enable"
        } else {
            "remoteControl/disable"
        },
        json!({"ephemeral":true}),
    )
}

impl Host {
    fn parse(value: &Value) -> Self {
        match value["status"].as_str() {
            Some("connected") => Self::Connected,
            Some("connecting") => Self::Connecting,
            Some("disabled") => Self::Disabled,
            Some("errored") => Self::Error,
            _ => Self::Unknown,
        }
    }
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Unknown => ("○", "Unavailable"),
            Self::Disabled => ("○", "Off"),
            Self::Connecting => ("◌", "Connecting"),
            Self::Connected => ("●", "Connected"),
            Self::Error => ("!", "Connection failed"),
            Self::Offline => ("×", "Backend offline"),
        }
    }
}

struct Ticket {
    code: String,
    manual: Option<String>,
    expires: i64,
    polling: bool,
}

impl Ticket {
    fn parse(r: &Value, environment: Option<&str>, now: i64) -> Option<Self> {
        let host = devices::id(&r["environmentId"])?;
        if environment.is_some_and(|id| id != host) {
            return None;
        }
        let code = devices::id(&r["pairingCode"]).filter(|s| s.len() <= 1024)?;
        let manual = r["manualPairingCode"]
            .as_str()
            .map(str::trim)
            .filter(|s| {
                s != &code
                    && (4..=32).contains(&s.len())
                    && s.bytes().any(|b| b.is_ascii_alphanumeric())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
            })
            .map(str::to_owned);
        Some(Self {
            code: code.to_owned(),
            manual,
            expires: r["expiresAt"].as_i64().filter(|&t| t > now)?,
            polling: false,
        })
    }
}

// Error text from the server may include account or connection details.
// Only known, static guidance is safe to show in a shareable status panel.
fn guidance(error: &Value) -> Option<&'static str> {
    let msg = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if error["code"] == -32601 || msg.contains("method not found") {
        Some("This backend lacks the requested Remote feature. Update Codex and reconnect.")
    } else if msg.contains("unauthorized") || msg.contains("401") || msg.contains("sign in") {
        Some("Check your ChatGPT sign-in in Settings, then retry Remote.")
    } else if msg.contains("forbidden") || msg.contains("403") {
        Some("Remote access was denied. Check that your ChatGPT workspace allows phone access.")
    } else if msg.contains("network") || msg.contains("dns") || msg.contains("timed out") {
        Some("Check your internet connection, then retry Remote.")
    } else {
        None
    }
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn pair_link(code: &str) -> String {
    let encoded = glib::Uri::escape_string(code, None, false);
    format!("https://chatgpt.com/codex/pair?pairing_code={encoded}")
}

fn qr_image(code: &str) -> Option<Vec<u8>> {
    qr_link(&pair_link(code))
}
pub(crate) fn qr_link(link: &str) -> Option<Vec<u8>> {
    // A pairing code belongs on the private pipe, never in the process list.
    let mut child = Command::new("/usr/bin/qrencode")
        .args(["-t", "PNG", "-o", "-", "-l", "M", "-s", "5", "-m", "4"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(link.as_bytes()).is_ok());
    let out = child.wait_with_output().ok()?;
    (wrote && out.status.success()).then_some(out.stdout)
}

fn explain(text: &str, class: &str) -> gtk::Label {
    let l = label(text, class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(50);
    l
}

fn key(name: &str, style: Style, tx: &Sender, action: fn() -> Action) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &label(name, "action"), style);
    let tx = tx.clone();
    b.connect_clicked(move |_| emit(&tx, Event::Remote(action())));
    b
}

pub struct Remote {
    pub phone: crate::companion::Phone,
    pub button: gtk::Button,
    marker: gtk::Label,
    caption: gtk::Label,
    handset: gtk::DrawingArea,
    tx: Sender,
    window: gtk::Window,
    name: gtk::Label,
    connection: gtk::Label,
    note: gtk::Label,
    info: gtk::Label,
    warning: gtk::Label,
    image: gtk::Picture,
    manual: gtk::Label,
    code: gtk::Button,
    qr: gtk::Button,
    retry: gtk::Button,
    restarting: bool,
    issue: Option<&'static str>,
    toggle: gtk::ToggleButton,
    toggle_epoch: Rc<Cell<Option<u64>>>,
    epoch: u64,
    signed: bool,
    preference: Preference,
    conflict: bool,
    owned: bool,
    clearing: bool,
    save_failed: bool,
    pair: gtk::Button,
    devices: devices::Manager,
    refresh: gtk::Button,
    host: Host,
    revision: u64,
    pending: Option<bool>,
    generation: u64,
    pairing: bool,
    ticket: Option<Ticket>,
}

impl Remote {
    pub fn new(parent: &gtk::ApplicationWindow, tx: &Sender) -> Self {
        let button = gtk::Button::new();
        button.update_property(&[gtk::accessible::Property::Label("Remote")]);
        let marker = label("○", "section");
        let caption = label("REMOTE", "section");
        let handset = crate::icons::icon("phone");
        handset.set_visible(false);
        let title = gtk::Box::new(Horizontal, 7);
        title.append(&marker);
        title.append(&caption);
        title.append(&handset);
        button.set_child(Some(&title));
        button.add_css_class("section");
        let sender = tx.clone();
        button.connect_clicked(move |_| emit(&sender, Event::Remote(Action::Open)));
        let window = gtk::Window::builder()
            .title("Codex Remote")
            .transient_for(parent)
            .default_width(482)
            .resizable(false)
            .hide_on_close(true)
            .destroy_with_parent(true)
            .build();
        let body = gtk::Box::new(Vertical, 12);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(20);
        body.set_margin_end(20);
        let phone = crate::companion::Phone::new(&window, tx);
        body.append(&label(
            "CHATGPT REMOTE   /   EXPERIMENTAL ON LINUX",
            "section",
        ));
        let row = gtk::Box::new(Horizontal, 10);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(14);
        row.set_margin_end(8);
        let connection = label("", "title");
        let name = crate::ui::short("");
        name.add_css_class("minor");
        let refresh = crate::icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh remote status"));
        let sender = tx.clone();
        refresh.connect_clicked(move |_| emit(&sender, Event::Remote(Action::Read)));
        let toggle = gtk::ToggleButton::new();
        toggle.add_css_class("attach-button");
        toggle.update_property(&[gtk::accessible::Property::Label("Remote phone access")]);
        let toggle_epoch = Rc::new(Cell::new(None));
        let guard = toggle_epoch.clone();
        let sender = tx.clone();
        toggle.connect_toggled(move |button| {
            if let Some(epoch) = guard.get() {
                emit(
                    &sender,
                    Event::Remote(Action::Switch(epoch, button.is_active())),
                );
            }
        });
        row.append(&toggle);
        row.append(&connection);
        row.append(&name);
        row.append(&refresh);
        body.append(&press::plate(&row, &row, Style::Field));
        let info = explain("", "minor");
        body.append(&info);
        body.append(&explain("Paired devices can access projects, files and tools on this computer. Pair only your own phone.",""));
        let warning = explain("", "error");
        body.append(&warning);
        body.append(&phone.button);
        // Keep the pairing controls within a laptop-height window, even
        // when GTK would otherwise scale the square QR to the panel width.
        let qr = gtk::Overlay::new();
        qr.set_halign(gtk::Align::Center);
        qr.set_size_request(250, 250);
        let image = gtk::Picture::new();
        image.set_can_shrink(true);
        image.set_content_fit(gtk::ContentFit::ScaleDown);
        image.set_visible(false);
        image
            .bind_property("visible", &qr, "visible")
            .sync_create()
            .build();
        qr.add_overlay(&image);
        body.append(&qr);
        let manual = label("", "title");
        manual.set_halign(gtk::Align::Center);
        manual.set_visible(false);
        body.append(&manual);
        let note = explain("", "minor");
        note.set_visible(false);
        body.append(&note);
        let buttons = gtk::Box::new(Horizontal, 8);
        let close = key("CLOSE", Style::Key, tx, || Action::Close);
        let spacer = gtk::Box::new(Horizontal, 0);
        spacer.set_hexpand(true);
        let pair = key("PAIR PHONE", Style::Primary, tx, || Action::Pair);
        let code = key("SHOW CODE", Style::Key, tx, || Action::Code);
        let show_qr = key("SHOW QR", Style::Key, tx, || Action::Qr);
        let retry = gtk::Button::new();
        press::key(&retry, &label("RETRY", "action"), Style::Primary);
        let guard = toggle_epoch.clone();
        let sender = tx.clone();
        retry.connect_clicked(move |_| {
            if let Some(epoch) = guard.get() {
                emit(&sender, Event::Remote(Action::Retry(epoch)));
            }
        });
        let devices = devices::Manager::new(tx);
        buttons.append(&close);
        buttons.append(&spacer);
        buttons.append(&devices.button);
        buttons.append(&retry);
        buttons.append(&code);
        buttons.append(&show_qr);
        buttons.append(&pair);
        body.append(&buttons);
        window.set_child(Some(&body));
        let sender = tx.clone();
        window.connect_visible_notify(move |w| {
            if !w.is_visible() {
                emit(&sender, Event::Remote(Action::Close));
            }
        });
        let keys = gtk::EventControllerKey::new();
        let sender = tx.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                emit(&sender, Event::Remote(Action::Close));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let remote = Self {
            phone,
            button,
            marker,
            caption,
            handset,
            window,
            tx: tx.clone(),
            connection,
            name,
            note,
            info,
            warning,
            image,
            manual,
            code,
            qr: show_qr,
            retry,
            restarting: false,
            issue: None,
            toggle,
            toggle_epoch,
            epoch: 0,
            signed: false,
            preference: Preference::default(),
            conflict: false,
            owned: false,
            clearing: false,
            save_failed: false,
            pair,
            devices,
            refresh,
            host: Host::Unknown,
            revision: 0,
            pending: None,
            generation: 0,
            pairing: false,
            ticket: None,
        };
        remote.render();
        remote
    }

    pub fn compact_button(&self) -> impl Fn(bool) + Clone + use<> {
        let (caption, handset) = (self.caption.downgrade(), self.handset.downgrade());
        move |compact| {
            if let (Some(caption), Some(handset)) = (caption.upgrade(), handset.upgrade()) {
                caption.set_visible(!compact);
                handset.set_visible(compact);
            }
        }
    }

    fn on(&self) -> bool {
        self.restarting
            || self.pending.unwrap_or(
                self.preference.enabled
                    || self.owned
                    || self.conflict
                    || matches!(self.host, Host::Connected | Host::Connecting | Host::Error),
            )
    }

    fn can_retry(&self) -> bool {
        self.signed
            && self.preference.enabled
            && !self.save_failed
            && self.pending.is_none()
            && !self.clearing
            && !self.conflict
            && (self.host == Host::Disabled
                || (self.owned
                    && matches!(self.host, Host::Error | Host::Unknown | Host::Connecting)))
    }

    fn render(&self) {
        self.phone.button.set_visible(self.ticket.is_none());
        let (mark, description) = if self.conflict {
            ("!", "Already online elsewhere")
        } else {
            self.host.text()
        };
        self.marker.set_text(mark);
        self.button
            .set_tooltip_text(Some(&format!("Phone access · {description}")));
        self.connection.set_text(if self.pending.is_some() {
            "Updating…"
        } else {
            description
        });
        let on = self.on();
        self.toggle_epoch.set(None);
        self.toggle.set_active(on);
        self.toggle.set_label(if on { "● ON" } else { "○ OFF" });
        self.toggle.set_tooltip_text(Some(if on {
            "Turn off Remote"
        } else {
            "Turn on Remote"
        }));
        self.toggle_epoch.set(Some(self.epoch));
        self.toggle.set_sensitive(
            self.pending.is_none()
                && (on || (self.signed && self.host == Host::Disabled && !self.clearing)),
        );
        let info = if self.save_failed {
            "Could not save your preference. Check your configuration folder before restarting."
        } else if self.preference.file.is_some() {
            "Remembered for this ChatGPT workspace. While on, Remote starts when Codex Native opens."
        } else if self.signed {
            "This session only. The backend did not supply both account and workspace IDs."
        } else {
            "Sign in to ChatGPT through Codex to use Remote."
        };
        self.info.set_text(info);
        let warning = if self.clearing {
            "Waiting for the previous account’s Remote session to stop. If it stays on, turn it off or restart Codex Native."
        } else if self.conflict {
            "Another Codex app server is already online (HTTP 409). Turn off Remote in the other app or quit that app. This server retries automatically. You can also turn off this switch to stop trying."
        } else if let Some(issue) = self.issue {
            issue
        } else if self.host == Host::Error {
            "Check your network and workspace access. If another Codex app has Remote on, turn it off there first."
        } else if self.host == Host::Disabled && self.can_retry() {
            "Remote is enabled in your settings but the host is off."
        } else {
            ""
        };
        self.warning.set_text(warning);
        self.warning.set_visible(!warning.is_empty());
        self.info.set_visible(self.ticket.is_none());
        self.retry.set_visible(self.can_retry());
        self.code.set_visible(
            self.image.is_visible() && self.ticket.as_ref().is_some_and(|t| t.manual.is_some()),
        );
        self.qr
            .set_visible(self.manual.is_visible() && self.image.paintable().is_some());
        self.pair.set_visible(self.connected() && !self.pairing);
        self.devices
            .render_button(self.connected() && !self.pairing, self.pending.is_some());
        self.refresh
            .set_sensitive(self.pending.is_none() && self.host != Host::Offline && !self.clearing);
        self.pair
            .set_sensitive(self.pending.is_none() && !self.pairing);
    }

    fn message(&self, text: &str, error: bool) {
        if error {
            self.note.add_css_class("error");
        } else {
            self.note.remove_css_class("error");
        }
        self.note.set_text(text);
        self.note.set_visible(!text.is_empty());
    }
    fn clear_pair(&mut self) {
        self.generation += 1;
        self.ticket = None;
        self.pairing = false;
        self.image.set_visible(false);
        self.image.set_paintable(None::<&gdk::Paintable>);
        self.manual.set_visible(false);
        self.manual.set_text("");
        self.message("", false);
    }

    pub fn connected(&self) -> bool {
        self.host == Host::Connected
            && self.signed
            && !self.conflict
            && !self.clearing
            && self.pending.is_none()
    }

    pub fn account(&mut self, r: &Value) {
        if self.host == Host::Offline {
            return;
        }
        self.phone.account(account_key(r));
        let preference = Preference::read(&glib::user_config_dir().join("codex-native/remote"), r);
        if self.signed && preference.file.is_some() && self.preference.file == preference.file {
            return;
        }
        self.epoch += 1;
        self.restarting = false;
        self.issue = None;
        self.devices.bind(None);
        self.clear_pair();
        self.name.set_text("");
        self.signed = r["account"]["type"] == "chatgpt";
        self.preference = preference;
        self.save_failed = false;
        self.conflict = false;
        self.host = Host::Unknown;
        // Never carry our enabled host across an account boundary. An already
        // pending disable can finish for the old account without a second RPC.
        self.clearing = self.owned;
        if !self.clearing || self.pending != Some(false) {
            self.revision += 1;
            self.pending = None;
            if self.clearing {
                emit(&self.tx, Event::Remote(Action::Clear));
            } else if !r.is_null() {
                emit(&self.tx, Event::Remote(Action::Read));
            }
        }
        self.render();
    }

    pub fn conflict(&mut self) {
        if self.host == Host::Offline || self.pending == Some(false) || self.clearing || !self.owned
        {
            return;
        }
        self.revision += 1;
        self.pending = None;
        self.conflict = true;
        self.preference.armed = false;
        self.host = Host::Error;
        self.devices.bind(None);
        self.clear_pair();
        self.render();
    }

    pub fn offline(&mut self) {
        self.phone.account(None);
        self.issue = None;
        self.restarting = false;
        self.revision += 1;
        self.pending = None;
        self.owned = false;
        self.clearing = false;
        self.conflict = false;
        self.host = Host::Offline;
        self.devices.bind(None);
        self.name.set_text("");
        self.clear_pair();
        self.render();
        self.message(
            "Close this panel and reconnect to Codex with Ctrl+Shift+L.",
            true,
        );
    }
    pub fn online(&mut self) {
        if self.host == Host::Offline {
            // The new process has no ephemeral host. Reload preferences for
            // its verified owner before asking it to enable phone access.
            self.signed = false;
            self.host = Host::Unknown;
            self.message("", false);
        }
    }

    pub fn status(&mut self, params: &Value) {
        if self.host == Host::Offline || self.clearing || self.restarting {
            return;
        }
        self.issue = None;
        let next = Host::parse(params);
        if next == Host::Disabled && self.pending != Some(true) {
            if self.pending == Some(false) {
                self.conflict = false;
            }
            if !self.conflict {
                self.owned = false;
            }
            self.pending = None;
        } else if matches!(next, Host::Connected | Host::Error) && self.pending == Some(true) {
            self.pending = None;
        }
        if self.pending.is_none() {
            self.revision += 1;
        }
        if next == Host::Connected {
            self.conflict = false;
        }
        let environment = if next == Host::Connected && self.signed && self.pending.is_none() {
            devices::id(&params["environmentId"])
        } else {
            None
        };
        let changed = self.devices.bind(environment);
        if changed || next != self.host || next != Host::Connected {
            self.clear_pair();
        }
        self.host = next;
        self.name.set_text(
            &params["serverName"]
                .as_str()
                .unwrap_or_default()
                .replace('\0', "�"),
        );
        if self.host == Host::Unknown && !self.conflict {
            self.message("This Codex backend did not confirm remote support.", true);
        }
        if self.pending.is_none() && !self.conflict && self.preference.start_once(next) {
            emit(&self.tx, Event::Remote(Action::Start(self.epoch)));
        }
        self.render();
    }

    fn switch(&mut self, enable: bool) -> Option<(Request, &'static str, Value)> {
        self.issue = None;
        self.devices.bind(None);
        self.clear_pair();
        self.revision += 1;
        self.owned |= enable;
        self.pending = Some(enable);
        self.render();
        let (method, params) = switch_params(enable);
        Some((Request::Switch(self.revision), method, params))
    }

    fn schedule_tick(&self) {
        let generation = self.generation;
        let tx = self.tx.clone();
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            emit(&tx, Event::Remote(Action::Tick(generation)))
        });
    }

    pub fn action(&mut self, a: Action) -> Option<(Request, &'static str, Value)> {
        match a {
            Action::Open => {
                self.window.present();
                return self.action(Action::Read);
            }
            Action::Close => {
                self.devices.close();
                self.window.set_visible(false);
                self.clear_pair();
                self.render();
            }
            Action::Read
                if self.pending.is_none() && self.host != Host::Offline && !self.clearing =>
            {
                self.revision += 1;
                return Some((
                    Request::Read(self.revision),
                    "remoteControl/status/read",
                    Value::Null,
                ));
            }
            Action::Start(epoch)
                if epoch == self.epoch
                    && self.preference.enabled
                    && self.pending.is_none()
                    && self.host == Host::Disabled
                    && !self.clearing
                    && !self.conflict
                    && !self.owned =>
            {
                return self.switch(true);
            }
            Action::Clear if self.clearing && self.pending.is_none() => return self.switch(false),
            Action::Retry(epoch)
                if epoch == self.epoch && self.can_retry() && self.window.is_visible() =>
            {
                // Reset only a host we started. Do not write a temporary
                // disabled setting or restart on an unsolicited status event.
                self.preference.armed = false;
                self.restarting = self.owned;
                return self.switch(!self.restarting);
            }
            Action::Switch(epoch, enable) => {
                if epoch != self.epoch
                    || self.pending.is_some()
                    || self.on() == enable
                    || (enable && (!self.signed || self.host != Host::Disabled || self.clearing))
                {
                    self.render();
                    return None;
                }
                if !self.clearing {
                    self.save_failed = self.preference.set(enable).is_err();
                }
                if (enable && self.save_failed) || self.host == Host::Offline {
                    self.render();
                    return None;
                }
                return self.switch(enable);
            }
            Action::DismissDevices if !self.devices.visible() => self.devices.close(),
            Action::Devices
                if self.connected()
                    && self.pending.is_none()
                    && !self.pairing
                    && self.window.is_visible() =>
            {
                return self.devices.open(&self.window);
            }
            Action::Device(serial, step)
                if self.connected() && self.pending.is_none() && self.window.is_visible() =>
            {
                return self.devices.step(serial, step);
            }
            Action::Pair
                if self.connected()
                    && self.pending.is_none()
                    && !self.devices.visible()
                    && !self.pairing
                    && self.window.is_visible() =>
            {
                self.clear_pair();
                self.pairing = true;
                self.render();
                self.message("Requesting a temporary QR code…", false);
                return Some((
                    Request::Pair(self.generation),
                    "remoteControl/pairing/start",
                    json!({"manualCode":true}),
                ));
            }
            Action::Code | Action::Qr if self.ticket.is_some() => {
                if matches!(a, Action::Code) {
                    if let Some(text) = self.ticket.as_ref().and_then(|t| t.manual.as_deref()) {
                        self.image.set_visible(false);
                        self.manual.set_text(text);
                        self.manual.set_visible(true);
                    }
                } else if self.image.paintable().is_some() {
                    self.manual.set_visible(false);
                    self.manual.set_text("");
                    self.image.set_visible(true);
                }
                self.render();
                return self.poll();
            }
            Action::Image(n, data) if self.generation == n && self.ticket.is_some() => {
                let image = data
                    .and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok());
                if let Some(texture) = image {
                    self.image.set_paintable(Some(&texture));
                    self.image.set_visible(true);
                    self.render();
                    self.schedule_tick();
                    return self.poll();
                }
                if self.ticket.as_ref().is_some_and(|t| t.manual.is_some()) {
                    self.schedule_tick();
                    return self.action(Action::Code);
                }
                self.clear_pair();
                self.render();
                self.message(
                    "Unable to draw the code. Install qrencode and try again.",
                    true,
                );
            }
            Action::Tick(n) if self.generation == n && self.ticket.is_some() => {
                self.schedule_tick();
                return self.poll();
            }
            _ => {}
        }
        None
    }

    fn poll(&mut self) -> Option<(Request, &'static str, Value)> {
        let ticket = self.ticket.as_ref()?;
        let left = ticket.expires - unix_time();
        if left <= 0 {
            self.clear_pair();
            self.render();
            self.message("Code expired. Select Pair phone for a new one.", false);
            return None;
        }
        let how = if self.manual.is_visible() {
            "Enter this code in ChatGPT on your phone."
        } else {
            "Scan with your phone and open ChatGPT."
        };
        self.message(
            &format!("{how} Use the same account and workspace. Expires in {left}s."),
            false,
        );
        let ticket = self.ticket.as_mut()?;
        if ticket.polling {
            return None;
        }
        ticket.polling = true;
        Some((
            Request::Claimed(self.generation),
            "remoteControl/pairing/status",
            json!({"pairingCode":ticket.code}),
        ))
    }

    pub fn timeout(&mut self, req: Request) {
        self.finish(req, &Value::Null, true);
    }

    pub fn response(&mut self, req: Request, v: &Value) {
        self.finish(req, v, false);
    }

    fn finish(&mut self, req: Request, v: &Value, timed_out: bool) {
        let r = &v["result"];
        match req {
            Request::Read(rev) | Request::Switch(rev) if rev == self.revision => {
                let operation = self.pending.take();
                let retry = std::mem::take(&mut self.restarting);
                if timed_out || !v["error"].is_null() {
                    if v["error"]["message"]
                        .as_str()
                        .is_some_and(|s| s.contains("Remote app server already online"))
                        && self.owned
                        && operation != Some(false)
                    {
                        self.conflict();
                        return;
                    }
                    self.devices.bind(None);
                    self.clear_pair();
                    self.host = if operation == Some(true) {
                        Host::Error
                    } else {
                        Host::Unknown
                    };
                    self.issue = Some(if operation == Some(false) {
                        "Remote may still be on. Turn it off again or close Codex Native."
                    } else if timed_out {
                        "No reply from Remote in 12 seconds. Refresh to check the connection."
                    } else {
                        guidance(&v["error"]).unwrap_or(if operation == Some(true) {
                            "Could not start Remote. Check your network and ChatGPT workspace access."
                        } else {
                            "Could not read Remote status. Refresh to try again."
                        })
                    });
                    self.render();
                } else {
                    if operation == Some(false) {
                        if Host::parse(r) != Host::Disabled {
                            self.host = Host::Unknown;
                            self.issue =
                                Some("Remote has not confirmed that it stopped. Refresh to check.");
                            self.render();
                            return;
                        }
                        self.conflict = false;
                        // Only the explicit disable reply can confirm the
                        // previous session is gone after switching accounts.
                        self.clearing = false;
                    }
                    self.status(r);
                    if retry && operation == Some(false) && self.host == Host::Disabled {
                        emit(&self.tx, Event::Remote(Action::Start(self.epoch)));
                    }
                }
            }
            Request::Devices(serial) => self.devices.response(serial, v),
            Request::Pair(n) if n == self.generation => {
                let Some(ticket) = Ticket::parse(r, self.devices.environment(), unix_time()) else {
                    self.clear_pair();
                    self.render();
                    self.message(
                        if timed_out {
                            "Pairing timed out. Select Pair phone to try again."
                        } else {
                            guidance(&v["error"]).unwrap_or("Pairing unavailable. Refresh Remote and check your account and workspace.")
                        },
                        true,
                    );
                    return;
                };
                let code = ticket.code.clone();
                self.ticket = Some(ticket);
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    emit(&tx, Event::Remote(Action::Image(n, qr_image(&code))))
                });
            }
            Request::Claimed(n) if n == self.generation => {
                match r["claimed"].as_bool() {
                    Some(false) => {
                        if let Some(ticket) = &mut self.ticket {
                            ticket.polling = false;
                        }
                    }
                    Some(true) => {
                        self.clear_pair();
                        self.render();
                        self.message("Code claimed. Open Codex or Remote in ChatGPT and choose this computer.",false);
                    }
                    None => {
                        self.clear_pair();
                        self.render();
                        self.message(
                            "Could not verify pairing. Check your phone before trying again.",
                            true,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(user: &str, workspace: &str) -> Value {
        json!({"account":{"type":"chatgpt"},"userId":user,"workspaceRouting":{"chatgptAccountId":workspace}})
    }

    #[test]
    fn pairing_binds_the_ticket_to_the_current_host_and_expiry() {
        let response = json!({"pairingCode":"qr-only", "environmentId":"east", "expiresAt":500,
            "manualPairingCode":" A123-BC45 "});
        let ticket = Ticket::parse(&response, Some("east"), 499).unwrap();
        assert_eq!(ticket.manual.as_deref(), Some("A123-BC45"));
        assert_eq!(ticket.code, "qr-only");
        assert!(Ticket::parse(&response, Some("west"), 499).is_none());
        assert!(Ticket::parse(&response, Some("east"), 500).is_none());
        let mut malformed = response;
        malformed["environmentId"] = Value::Null;
        assert!(Ticket::parse(&malformed, None, 499).is_none());
    }

    #[test]
    fn manual_mode_never_uses_the_qr_token_or_invalid_code() {
        for manual in [
            Value::Null,
            json!("qr-only"),
            json!("A123\nBC45"),
            json!("----"),
            json!("http://example.invalid"),
            json!("a".repeat(33)),
        ] {
            let response = json!({"pairingCode":"qr-only", "environmentId":"east",
                "expiresAt":10, "manualPairingCode":manual});
            let ticket = Ticket::parse(&response, None, 1).unwrap();
            assert!(ticket.manual.is_none());
            assert_eq!(ticket.code, "qr-only");
        }
    }

    #[test]
    fn diagnostics_only_use_public_copy() {
        for (error, hint) in [
            (json!({"code":-32601,"message":"private"}), "Update Codex"),
            (json!({"message":"HTTP 403 private"}), "workspace"),
            (json!({"message":"HTTP 401 private"}), "sign-in"),
            (json!({"message":"DNS failure private"}), "internet"),
        ] {
            let text = guidance(&error).unwrap();
            assert!(text.contains(hint));
            assert!(!text.contains("private"));
        }
        assert!(guidance(&json!({"message":"unknown private error"})).is_none());
    }

    #[test]
    fn startup_needs_both_identifiers_and_never_uses_email_or_id_in_filenames() {
        let valid = account("test-user", "test-team");
        let key = account_key(&valid).unwrap();
        assert_eq!(key.len(), 64);
        assert!(key.bytes().all(|c| c.is_ascii_hexdigit()));
        for other in [
            account("other-user", "test-team"),
            account("test-user", "other-team"),
        ] {
            assert_ne!(account_key(&other).unwrap(), key);
        }
        for invalid in [
            Value::Null,
            account(" ", "team"),
            account("user", ""),
            json!({"account":{"type":"chatgpt","email":"fake@example.invalid"}}),
            json!({"account":{"type":"apiKey"},"userId":"a","workspaceRouting":{"chatgptAccountId":"b"}}),
        ] {
            assert!(account_key(&invalid).is_none());
        }
    }

    #[test]
    fn saved_setting_is_per_workspace_and_corrupt_data_defaults_off() {
        let root = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let user = account("local-test", "space-a");
        let mut p = Preference::read(&root, &user);
        assert!(!p.enabled && !p.armed);
        p.set(true).unwrap();
        let mut restored = Preference::read(&root, &user);
        assert!(restored.enabled && restored.armed);
        assert!(!Preference::read(&root, &account("local-test", "space-b")).enabled);
        assert!(!Preference::read(&root, &account("other", "space-a")).enabled);
        restored.set(false).unwrap();
        assert!(!Preference::read(&root, &user).enabled);
        let path = restored.file.as_ref().unwrap();
        assert_eq!(fs::read(path).unwrap(), b"false");
        fs::write(path, br#"{"on":true}"#).unwrap();
        assert!(!Preference::read(&root, &user).enabled);
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn startup_is_once_only_and_never_takes_over_an_existing_session() {
        for first in [
            Host::Disabled,
            Host::Connected,
            Host::Connecting,
            Host::Error,
        ] {
            let mut p = Preference {
                enabled: true,
                armed: true,
                ..Default::default()
            };
            assert!(!p.start_once(Host::Unknown));
            assert_eq!(p.start_once(first), first == Host::Disabled);
            assert!(!p.start_once(Host::Disabled));
            assert!(!p.start_once(Host::Error));
        }
        assert!(!Preference::default().start_once(Host::Disabled));
        assert_eq!(
            switch_params(true),
            ("remoteControl/enable", json!({"ephemeral":true}))
        );
        assert_eq!(
            switch_params(false),
            ("remoteControl/disable", json!({"ephemeral":true}))
        );
    }

    #[test]
    fn pairing_url_escapes_the_entire_query_value() {
        assert_eq!(
            pair_link("test/+ ?#=&"),
            "https://chatgpt.com/codex/pair?pairing_code=test%2F%2B%20%3F%23%3D%26"
        );
    }
    #[test]
    fn only_connected_means_connected() {
        assert!(Host::parse(&json!({"status":"connected"})) == Host::Connected);
        for state in ["connecting", "disabled", "errored", "unexpected"] {
            assert!(Host::parse(&json!({"status":state})) != Host::Connected);
        }
    }
}
