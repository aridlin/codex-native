//! Modal, connection-scoped list. The only route to a revoke request is a
//! second, explicit confirmation against the same result and environment.
use super::{Action, Event, Request, Sender, Style, emit, explain, key, label, press};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::collections::HashSet;

type Rpc = (Request, &'static str, Value);
const LIMIT: usize = 20;
const UNAVAILABLE: &str = "Could not load paired devices. Check Remote access and backend support.";

pub(super) fn id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
}

fn clean(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().chars().take(96).map(|c| {
        if c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {' '} else {c}
    }).collect()
}

struct Device {
    id: String,
    name: String,
    tag: String,
    detail: String,
    seen: String,
}

impl Device {
    fn parse(item: &Value) -> Option<Self> {
        let id = id(&item["clientId"])?;
        // Distinguish devices with identical labels without displaying client IDs.
        let hash = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, id.as_bytes())?;
        let tag = hash[..6].to_ascii_uppercase();
        let name = ["displayName", "deviceModel", "deviceType"]
            .into_iter()
            .map(|k| clean(&item[k]))
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "Unnamed device".into());
        let os = format!("{} {}", clean(&item["platform"]), clean(&item["osVersion"]));
        let model = clean(&item["deviceModel"]);
        let app = clean(&item["appVersion"]);
        let mut details = vec![];
        if !model.is_empty() && model != name {
            details.push(model);
        }
        if !os.trim().is_empty() {
            details.push(os.trim().to_owned());
        }
        if !app.is_empty() {
            details.push(format!("App {app}"));
        }
        let seen = item["lastSeenAt"]
            .as_i64()
            .filter(|n| *n > 0)
            .map(|n| if n >= 100_000_000_000 { n / 1000 } else { n })
            .and_then(|n| glib::DateTime::from_unix_local(n).ok())
            .and_then(|t| t.format("%d %b %Y  %H:%M").ok())
            .map(|s| format!("Last seen  {s}"))
            .unwrap_or_else(|| "Last seen unknown".into());
        Some(Self {
            id: id.into(),
            name,
            tag,
            detail: details.join("  ·  "),
            seen,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Refresh,
    Next,
    Previous,
    Select(usize),
    Cancel,
    Confirm,
    Close,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Browse,
    Loading,
    Confirm(usize),
    Revoking(usize),
}

#[derive(Default)]
struct Directory {
    mode: Mode,
    // Empty = first page. Keep only the cursors for pages we can go back to.
    cursors: Vec<String>,
    next: Option<String>,
    devices: Vec<Device>,
    note: &'static str,
}

impl Directory {
    fn fetch(&mut self, environment: &str) -> (&'static str, Value) {
        self.mode = Mode::Loading;
        self.devices.clear();
        self.next = None;
        self.note = "Checking paired devices…";
        let mut p = json!({"environmentId":environment,"limit":LIMIT,"order":"desc"});
        if let Some(cursor) = self.cursors.last() {
            p["cursor"] = json!(cursor);
        }
        ("remoteControl/client/list", p)
    }

    fn step(&mut self, environment: &str, step: Step) -> Option<(&'static str, Value)> {
        match (self.mode, step) {
            (Mode::Browse, Step::Refresh) => self.cursors.clear(),
            (Mode::Browse, Step::Next) => self.cursors.push(self.next.take()?),
            (Mode::Browse, Step::Previous) => {
                self.cursors.pop()?;
            }
            (Mode::Browse, Step::Select(i)) if i < self.devices.len() => {
                self.mode = Mode::Confirm(i);
                return None;
            }
            (Mode::Confirm(_), Step::Cancel) => {
                self.mode = Mode::Browse;
                return None;
            }
            (Mode::Confirm(i), Step::Confirm) => {
                let device = self.devices.get(i)?;
                self.mode = Mode::Revoking(i);
                return Some((
                    "remoteControl/client/revoke",
                    json!({"environmentId":environment,"clientId":device.id}),
                ));
            }
            _ => return None,
        }
        Some(self.fetch(environment))
    }
    fn page(&mut self, result: &Value) -> Option<()> {
        let data = result["data"].as_array()?;
        if data.len() > LIMIT {
            return None;
        }
        let mut unique = HashSet::new();
        let mut devices = vec![];
        for item in data {
            let device = Device::parse(item)?;
            if unique.insert(device.id.clone()) {
                devices.push(device);
            }
        }
        self.next = match &result["nextCursor"] {
            Value::Null => None,
            raw => {
                let cursor = id(raw)?;
                if self.cursors.len() >= 256 || self.cursors.iter().any(|c| c == cursor) {
                    return None;
                }
                Some(cursor.into())
            }
        };
        self.devices = devices;
        self.note = if self.devices.is_empty() {
            if self.cursors.is_empty() && self.next.is_none() {
                "No devices are paired with this computer."
            } else {
                "No devices on this page."
            }
        } else {
            ""
        };
        Some(())
    }
    fn response(&mut self, msg: &Value) {
        let result = &msg["result"];
        let ok = msg["error"].is_null() && result.is_object();
        match self.mode {
            Mode::Loading => {
                if !ok || self.page(result).is_none() {
                    self.note = UNAVAILABLE;
                }
            }
            Mode::Revoking(index) if ok && index < self.devices.len() => {
                self.devices.remove(index);
                self.note = "Access revoked for this device.";
            }
            Mode::Revoking(_) => {
                self.note = "Could not confirm revocation. Refresh to check device access."
            }
            _ => return,
        }
        self.mode = Mode::Browse;
    }
}

pub(super) struct Manager {
    pub button: gtk::Button,
    tx: Sender,
    environment: Option<String>,
    serial: u64,
    window: Option<gtk::Window>,
    directory: Directory,
}

impl Manager {
    pub fn new(tx: &Sender) -> Self {
        Self {
            button: key("DEVICES", Style::Key, tx, || Action::Devices),
            tx: tx.clone(),
            environment: None,
            serial: 0,
            window: None,
            directory: Directory::default(),
        }
    }
    pub fn render_button(&self, connected: bool, busy: bool) {
        self.button.set_visible(connected);
        self.button
            .set_sensitive(!busy && self.environment.is_some());
        self.button
            .set_tooltip_text(Some(if self.environment.is_none() {
                "Remote did not supply an environment. Refresh the connection status."
            } else {
                "Manage paired devices"
            }));
    }
    pub fn environment(&self) -> Option<&str> {
        self.environment.as_deref()
    }
    pub fn bind(&mut self, environment: Option<&str>) -> bool {
        if self.environment.as_deref() == environment {
            return false;
        }
        self.close();
        self.environment = environment.map(str::to_owned);
        true
    }
    pub fn visible(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.is_visible())
    }
    pub fn close(&mut self) {
        self.serial += 1;
        self.directory = Directory::default();
        if let Some(window) = self.window.take() {
            window.destroy();
        }
    }
    pub fn open(&mut self, parent: &gtk::Window) -> Option<Rpc> {
        self.environment.as_ref()?;
        if self.visible() {
            return None;
        }
        self.close();
        let window = gtk::Window::builder()
            .title("Paired devices")
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(535)
            .default_height(420)
            .build();
        let tx = self.tx.clone();
        window.connect_hide(move |_| emit(&tx, Event::Remote(Action::DismissDevices)));
        self.window = Some(window.clone());
        let (method, p) = self.directory.fetch(self.environment.as_deref()?);
        self.render();
        window.present();
        Some((Request::Devices(self.serial), method, p))
    }
    pub fn step(&mut self, serial: u64, step: Step) -> Option<Rpc> {
        if self.serial != serial || !self.visible() {
            return None;
        }
        if step == Step::Close {
            self.close();
            return None;
        }
        if matches!(self.directory.mode, Mode::Loading | Mode::Revoking(_)) {
            return None;
        }
        let request = self.directory.step(self.environment.as_deref()?, step);
        self.render();
        request.map(|(method, p)| (Request::Devices(self.serial), method, p))
    }
    pub fn response(&mut self, serial: u64, msg: &Value) {
        if serial != self.serial || !self.visible() {
            return;
        }
        self.directory.response(msg);
        self.render();
    }

    fn button(&self, text: &str, style: Style, step: Step) -> gtk::Button {
        let button = gtk::Button::new();
        press::key(&button, &label(text, "action"), style);
        let serial = self.serial;
        let tx = self.tx.clone();
        button.connect_clicked(move |_| emit(&tx, Event::Remote(Action::Device(serial, step))));
        button
    }
    fn render(&mut self) {
        self.serial += 1;
        let Some(window) = &self.window else { return };
        let directory = &self.directory;
        let body = gtk::Box::new(V, 12);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(16);
        body.set_margin_bottom(16);
        let head = gtk::Box::new(H, 10);
        let title = label("REMOTE   /   PAIRED DEVICES", "section");
        title.set_hexpand(true);
        head.append(&title);
        body.append(&head);
        let bottom = gtk::Box::new(H, 8);
        let gap = gtk::Box::new(H, 0);
        gap.set_hexpand(true);
        let mut escape = Step::Close;
        let focus;
        match directory.mode {
            Mode::Confirm(i) | Mode::Revoking(i) => {
                let sending = matches!(directory.mode, Mode::Revoking(_));
                let device = &directory.devices[i];
                let panel = gtk::Box::new(V, 12);
                panel.set_margin_start(16);
                panel.set_margin_end(24);
                panel.set_margin_top(20);
                panel.set_margin_bottom(20);
                panel.append(&label(
                    if sending {
                        "REVOKING ACCESS…"
                    } else {
                        "REVOKE ACCESS?"
                    },
                    "error",
                ));
                panel.append(&card(device, true));
                panel.append(&explain(
                    "This device will lose its pairing with this computer. Other devices will keep their access.",
                    "",
                ));
                body.append(&scrolling(&panel));
                if sending {
                    focus = self.button("CLOSE", Style::Key, Step::Close);
                    bottom.append(&focus);
                } else {
                    escape = Step::Cancel;
                    focus = self.button("CANCEL", Style::Key, Step::Cancel);
                    bottom.append(&focus);
                    bottom.append(&gap);
                    bottom.append(&self.button("REVOKE ACCESS", Style::Danger, Step::Confirm));
                }
            }
            Mode::Browse | Mode::Loading => {
                let loading = directory.mode == Mode::Loading;
                head.append(&label(
                    &format!("PAGE  {}", directory.cursors.len() + 1),
                    "minor",
                ));
                let rows = gtk::Box::new(V, 10);
                rows.set_margin_top(12);
                rows.set_margin_bottom(12);
                rows.set_margin_start(13);
                rows.set_margin_end(20);
                for (i, device) in directory.devices.iter().enumerate() {
                    if i != 0 {
                        rows.append(&gtk::Separator::new(H));
                    }
                    let line = gtk::Box::new(H, 10);
                    let info = card(device, false);
                    line.append(&info);
                    let revoke = self.button("REVOKE…", Style::Key, Step::Select(i));
                    revoke.set_valign(gtk::Align::Center);
                    revoke.set_tooltip_text(Some("Review which device will lose access"));
                    line.append(&revoke);
                    rows.append(&line);
                }
                if !directory.note.is_empty() {
                    let note = explain(directory.note, "minor");
                    if directory.note.starts_with("Could not") {
                        note.add_css_class("error");
                    }
                    rows.prepend(&note);
                }
                body.append(&scrolling(&rows));
                focus = self.button("CLOSE", Style::Key, Step::Close);
                bottom.append(&focus);
                bottom.append(&gap);
                let refresh = self.button("REFRESH", Style::Key, Step::Refresh);
                refresh.set_sensitive(!loading);
                bottom.append(&refresh);
                if !directory.cursors.is_empty() {
                    let prev = self.button("PREV", Style::Key, Step::Previous);
                    prev.set_sensitive(!loading);
                    bottom.append(&prev);
                }
                if directory.next.is_some() {
                    bottom.append(&self.button("NEXT", Style::Key, Step::Next));
                }
            }
        }
        body.append(&bottom);
        let keys = gtk::EventControllerKey::new();
        let serial = self.serial;
        let tx = self.tx.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape {
                emit(&tx, Event::Remote(Action::Device(serial, escape)));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        body.add_controller(keys);
        window.set_child(Some(&body));
        focus.grab_focus();
    }
}

// Keep the confirmation buttons reachable even with long device names and
// several wrapped metadata fields at a large desktop text scale.
fn scrolling(contents: &gtk::Box) -> gtk::Overlay {
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(110)
        .child(contents)
        .build();
    let pane = press::plate(&scroll, contents, Style::Panel);
    pane.set_vexpand(true);
    pane
}

fn card(device: &Device, expanded: bool) -> gtk::Box {
    let container = gtk::Box::new(V, 4);
    container.set_hexpand(true);
    let title = gtk::Box::new(H, 8);
    let name = if expanded {
        explain(&device.name, "title")
    } else {
        crate::ui::short(&device.name)
    };
    name.set_hexpand(true);
    name.add_css_class("title");
    title.append(&name);
    let tag = label(&format!("#{}", device.tag), "section");
    tag.set_tooltip_text(Some(
        "Local identifier to tell similarly named devices apart",
    ));
    title.append(&tag);
    container.append(&title);
    if !device.detail.is_empty() {
        let meta = if expanded {
            explain(&device.detail, "minor")
        } else {
            crate::ui::short(&device.detail)
        };
        meta.add_css_class("minor");
        container.append(&meta);
    }
    container.append(&label(&device.seen, "minor"));
    container
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_and_pagination_keep_the_environment_and_validate_cursors() {
        let mut d = Directory::default();
        let initial = d.fetch("east");
        assert_eq!(
            initial,
            (
                "remoteControl/client/list",
                json!({"environmentId":"east","limit":20,"order":"desc"})
            )
        );
        assert!(d.step("east", Step::Next).is_none());
        d.response(
            &json!({"result":{"data":[{"clientId":"a"},{"clientId":"a"}],"nextCursor":"page2"}}),
        );
        assert_eq!(d.devices.len(), 1);
        let more = d.step("east", Step::Next).unwrap();
        assert_eq!(
            more.1,
            json!({"environmentId":"east","cursor":"page2","limit":20,"order":"desc"})
        );
        d.response(&json!({"result":{"data":[],"nextCursor":"page2"}}));
        assert_eq!(d.note, UNAVAILABLE);
        assert!(d.next.is_none());
        assert_eq!(d.step("east", Step::Previous).unwrap(), initial);
    }
    #[test]
    fn only_a_second_explicit_step_can_remove_a_device() {
        let mut d = Directory::default();
        d.fetch("west");
        d.response(&json!({"result":{"data":[{"clientId":"a","displayName":"Phone"},{"clientId":"b","displayName":"Phone"}]}}));
        assert_ne!(d.devices[0].tag, d.devices[1].tag);
        for step in [
            Step::Confirm,
            Step::Select(2),
            Step::Select(1),
            Step::Cancel,
            Step::Confirm,
            Step::Select(1),
        ] {
            assert!(d.step("west", step).is_none());
        }
        let revoke = d.step("west", Step::Confirm).unwrap();
        assert_eq!(
            revoke,
            (
                "remoteControl/client/revoke",
                json!({"environmentId":"west","clientId":"b"})
            )
        );
        assert!(d.step("west", Step::Confirm).is_none());
        d.response(&json!({"error":{"message":"unauthorized"}}));
        assert_eq!(d.devices.len(), 2);
        assert!(!d.note.contains("unauthorized"));
        assert!(d.step("west", Step::Confirm).is_none());
        d.step("west", Step::Select(1));
        assert_eq!(d.step("west", Step::Confirm).unwrap(), revoke);
        d.response(&json!({"result":{}}));
        assert_eq!(d.devices.len(), 1);
        assert_eq!(d.devices[0].id, "a");
    }
    #[test]
    fn invalid_or_misleading_device_metadata_stays_out_of_the_ui() {
        for raw in [json!("  "), json!("bad\n"), Value::Null, json!(2)] {
            assert!(id(&raw).is_none());
        }
        let phone = Device::parse(
            &json!({"clientId":"test","displayName":"One\u{202e}two\u{0000}","lastSeenAt":-5}),
        )
        .unwrap();
        assert_eq!(phone.seen, "Last seen unknown");
        assert_eq!(phone.name, "One two ");
        let mut d = Directory::default();
        d.fetch("west");
        d.response(&json!({"result":{"data":[{"clientId":"valid"},{"displayName":"no ID"}]}}));
        assert!(d.devices.is_empty());
        assert_eq!(d.note, UNAVAILABLE);
    }
}
