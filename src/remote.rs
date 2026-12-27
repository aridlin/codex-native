// The bundled app server owns the remote connection. This client never opens a
// listener, persists pairing material or starts a separate background daemon.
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
    io::Write,
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub enum Action {
    Read,
    Open,
    Close,
    Enable,
    Disable,
    Pair,
    Image(u64, Option<Vec<u8>>),
    Tick(u64),
}

#[derive(Clone, Copy)]
pub enum Request {
    Read(u64),
    Switch(u64),
    Pair(u64),
    Claimed(u64),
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
    expires: i64,
    polling: bool,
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
        .is_some_and(|mut pipe| pipe.write_all(pair_link(code).as_bytes()).is_ok());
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
    pub button: gtk::Button,
    tx: Sender,
    window: gtk::Window,
    name: gtk::Label,
    connection: gtk::Label,
    note: gtk::Label,
    image: gtk::Picture,
    enable: gtk::Button,
    disable: gtk::Button,
    pair: gtk::Button,
    refresh: gtk::Button,
    host: Host,
    revision: u64,
    pending: bool,
    generation: u64,
    pairing: bool,
    ticket: Option<Ticket>,
}

impl Remote {
    pub fn new(parent: &gtk::ApplicationWindow, tx: &Sender) -> Self {
        let button = gtk::Button::with_label("○ REMOTE");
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
        body.append(&label(
            "PHONE ACCESS   /   EXPERIMENTAL ON LINUX",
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
        let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh remote status"));
        let sender = tx.clone();
        refresh.connect_clicked(move |_| emit(&sender, Event::Remote(Action::Read)));
        row.append(&connection);
        row.append(&name);
        row.append(&refresh);
        body.append(&press::plate(&row, &row, Style::Field));
        body.append(&explain("Enable for this session to let paired devices use this computer’s projects, files and tools. Pair only your own phone. Closing this panel keeps access on.",""));
        let image = gtk::Picture::new();
        image.set_halign(gtk::Align::Center);
        image.set_can_shrink(false);
        image.set_visible(false);
        body.append(&image);
        let note = explain("", "minor");
        note.set_visible(false);
        body.append(&note);
        let buttons = gtk::Box::new(Horizontal, 8);
        let close = key("CLOSE", Style::Key, tx, || Action::Close);
        let spacer = gtk::Box::new(Horizontal, 0);
        spacer.set_hexpand(true);
        let disable = key("DISABLE", Style::Danger, tx, || Action::Disable);
        let enable = key("ENABLE", Style::Primary, tx, || Action::Enable);
        let pair = key("PAIR PHONE", Style::Primary, tx, || Action::Pair);
        buttons.append(&close);
        buttons.append(&spacer);
        buttons.append(&disable);
        buttons.append(&enable);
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
            button,
            window,
            tx: tx.clone(),
            connection,
            name,
            note,
            image,
            enable,
            disable,
            pair,
            refresh,
            host: Host::Unknown,
            revision: 0,
            pending: false,
            generation: 0,
            pairing: false,
            ticket: None,
        };
        remote.render();
        remote
    }

    fn render(&self) {
        let (mark, description) = self.host.text();
        self.button.set_label(&format!("{mark} REMOTE"));
        self.button
            .set_tooltip_text(Some(&format!("Phone access · {description}")));
        self.connection.set_text(if self.pending {
            "Updating…"
        } else {
            description
        });
        self.enable.set_visible(self.host == Host::Disabled);
        self.disable.set_visible(matches!(
            self.host,
            Host::Connecting | Host::Connected | Host::Error
        ));
        self.pair.set_visible(self.connected());
        self.refresh
            .set_sensitive(!self.pending && self.host != Host::Offline);
        self.enable.set_sensitive(!self.pending);
        self.disable.set_sensitive(!self.pending);
        self.pair.set_sensitive(!self.pending && !self.pairing);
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
        self.message("", false);
    }

    pub fn connected(&self) -> bool {
        self.host == Host::Connected
    }

    pub fn offline(&mut self) {
        self.revision += 1;
        self.pending = false;
        self.host = Host::Offline;
        self.name.set_text("");
        self.clear_pair();
        self.render();
        self.message("Restart the client to reconnect to Codex.", true);
    }

    pub fn status(&mut self, params: &Value) {
        if self.host == Host::Offline {
            return;
        }
        self.revision += 1;
        self.pending = false;
        let next = Host::parse(params);
        if next != self.host || next != Host::Connected {
            self.clear_pair();
        }
        self.host = next;
        self.name
            .set_text(params["serverName"].as_str().unwrap_or_default());
        match self.host {
            Host::Error=>self.message("Check your ChatGPT sign-in, network and workspace access. Disable to reset the connection.",true),
            Host::Unknown=>self.message("This Codex backend did not confirm remote support.",true),
            _=>{}
        }
        self.render();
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
                self.window.set_visible(false);
                self.clear_pair();
                self.render();
            }
            Action::Read if !self.pending && self.host != Host::Offline => {
                self.revision += 1;
                return Some((
                    Request::Read(self.revision),
                    "remoteControl/status/read",
                    Value::Null,
                ));
            }
            Action::Enable | Action::Disable if !self.pending && self.window.is_visible() => {
                let enable = matches!(a, Action::Enable);
                if (enable && self.host != Host::Disabled)
                    || (!enable && !self.disable.is_visible())
                {
                    return None;
                }
                self.clear_pair();
                self.revision += 1;
                self.pending = true;
                self.render();
                let method = if enable {
                    "remoteControl/enable"
                } else {
                    "remoteControl/disable"
                };
                return Some((
                    Request::Switch(self.revision),
                    method,
                    json!({"ephemeral":true}),
                ));
            }
            Action::Pair
                if self.connected()
                    && !self.pending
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
            Action::Image(n, data) if self.generation == n && self.ticket.is_some() => {
                let image = data
                    .and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok());
                if let Some(texture) = image {
                    self.image.set_paintable(Some(&texture));
                    self.image.set_visible(true);
                    self.schedule_tick();
                    return self.poll();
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
        self.message(&format!("Scan with your phone and open ChatGPT. Use the same account and workspace. Expires in {left}s."),false);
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

    pub fn response(&mut self, req: Request, v: &Value) {
        let r = &v["result"];
        match req {
            Request::Read(rev) | Request::Switch(rev) if rev == self.revision => {
                self.pending = false;
                if !v["error"].is_null() {
                    self.clear_pair();
                    self.message("Remote request failed. Check your ChatGPT login and workspace policy, then refresh status.",true);
                    self.render();
                } else {
                    self.status(r);
                }
            }
            Request::Pair(n) if n == self.generation => {
                let code = r["pairingCode"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.contains('\0'));
                let expires = r["expiresAt"].as_i64().filter(|&t| t > unix_time());
                let (Some(code), Some(expires)) = (code, expires) else {
                    self.clear_pair();
                    self.render();
                    self.message(
                        "Pairing unavailable. Check your account and workspace support for Remote.",
                        true,
                    );
                    return;
                };
                self.ticket = Some(Ticket {
                    code: code.into(),
                    expires,
                    polling: false,
                });
                let tx = self.tx.clone();
                let code = code.to_owned();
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
