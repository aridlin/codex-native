// Freedesktop notifications work with independent NON_UNIQUE app windows.
// Keep conversation text, commands, filenames and account data off lock screens.
mod banner;
mod history;
mod mute;
mod phone;
mod snooze;
use crate::{Client, Event, Sender, emit};
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::{
    cell::RefCell, collections::HashMap, fs, os::unix::fs::DirBuilderExt, path::PathBuf, rc::Rc,
};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const ICON: &str = "io.github.aridlin.CodexNative";

#[derive(Clone, Copy)]
pub enum Alert {
    GoalBlocked,
    GoalDone,
    GoalLimit,
    Question,
    Approval,
    Denied,
    Disconnected,
    Done,
    Failed,
    Limit,
}
impl Alert {
    fn message(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::GoalBlocked => (
                "results",
                "Goal blocked",
                "Open the conversation to review the next step.",
            ),
            Self::GoalDone => (
                "results",
                "Goal completed",
                "Open the conversation to see the result.",
            ),
            Self::GoalLimit => (
                "results",
                "Goal limit reached",
                "Check the goal budget or account allowance.",
            ),
            Self::Question => (
                "questions",
                "Codex has a question",
                "Choose an answer or write your own.",
            ),
            Self::Approval => (
                "approvals",
                "Permission requested",
                "Review the request in Codex Native.",
            ),
            Self::Denied => (
                "approvals",
                "Auto review denied a request",
                "Open Approvals with F7 to see the decision.",
            ),
            Self::Done => ("results", "Task completed", "Your reply is ready."),
            Self::Disconnected => (
                "results",
                "Codex disconnected",
                "Open the interrupted chat to reconnect and check its saved messages.",
            ),
            Self::Failed => (
                "results",
                "Task failed",
                "Open the conversation for details.",
            ),
            Self::Limit => (
                "results",
                "Chat limit reached",
                "Check the remaining allowance or token limit.",
            ),
        }
    }
    fn payload(self) -> glib::Variant {
        let (_, title, body) = self.message();
        let hints = HashMap::from([("desktop-entry", ICON.to_variant())]);
        (
            "Codex Native",
            0u32,
            ICON,
            title,
            body,
            vec!["default", "Open"],
            hints,
            -1i32,
        )
            .to_variant()
    }
    pub fn send(self, client: &Client) {
        if let Some(id) = &client.active.id {
            self.send_for(client, false, id);
        }
    }

    pub fn send_for(self, client: &Client, web: bool, id: &str) {
        if id.is_empty() {
            return;
        }
        // Record only alerts accepted by the existing task router. Desktop
        // preferences and daemon availability affect banners independently.
        let router = &client.active.receipts.alerts.0;
        let serial = router.borrow_mut().history.record(client, self, web, id);
        let window = &client.ui.window;
        let current = if client.web.active {
            client.web.id.as_deref()
        } else {
            client.active.id.as_deref()
        };
        let visible = client.visible_page()
            && window.is_active()
            && client.ui.panel.is_mapped()
            && client.web.active == web
            && current == Some(id);
        let prefs = read();
        if router.borrow_mut().mutes.check(web, id) {
            return;
        }
        // Phone visibility is independent of the laptop window's focus.
        if !web && self.enabled(&prefs, false) {
            router.borrow_mut().phone.push(self, id);
        }
        if !self.enabled(&prefs, visible) {
            return;
        }
        let target = Target {
            web,
            id: id.into(),
            token: None,
        };
        let weak = window.downgrade();
        let anchor = client.ui.notices.downgrade();
        let tx = client.active.tx.clone();
        let generation = router.borrow().generation;
        let routes = Rc::downgrade(router);
        glib::MainContext::default().spawn_local(async move {
            let bus = gio::bus_get_future(gio::BusType::Session).await;
            let Some(registry) = routes.upgrade() else {
                return;
            };
            if registry.borrow().generation != generation
                || weak.upgrade().is_none()
                || registry.borrow().mutes.contains(web, &target.id)
            {
                return;
            }
            let Ok(bus) = bus else {
                self.fallback(&registry, &weak, &anchor, tx, serial);
                return;
            };
            Routes::listen(&registry, &bus, tx.clone(), weak.clone());
            let epoch = registry.borrow().generation;
            bus.call(
                Some(SERVICE),
                PATH,
                SERVICE,
                "Notify",
                Some(&self.payload()),
                None,
                gio::DBusCallFlags::NONE,
                3000,
                gio::Cancellable::NONE,
                move |answer| {
                    let Some(registry) = routes.upgrade() else {
                        return;
                    };
                    match answer {
                        Ok(v) => {
                            if let Some((id,)) = v.get::<(u32,)>()
                                && serial
                                    .is_none_or(|s| registry.borrow().history.target(s).is_some())
                            {
                                registry.borrow_mut().register(epoch, id, target);
                            }
                        }
                        Err(error)
                            if no_service(&error)
                                && registry.borrow().generation == epoch
                                && !registry.borrow().mutes.contains(web, &target.id) =>
                        {
                            self.fallback(&registry, &weak, &anchor, tx, serial);
                        }
                        _ => {}
                    }
                },
            );
        });
    }

    // Hyprland can show a short, non-interactive banner on minimal desktops
    // without a notification daemon. Only generic, fixed strings leave GTK.
    fn hyprland_banner(self) {
        if !["HYPRLAND_INSTANCE_SIGNATURE", "WAYLAND_DISPLAY"]
            .iter()
            .all(|key| std::env::var_os(key).is_some_and(|s| !s.is_empty()))
        {
            return;
        }
        let (icon, color) = match self {
            Self::Done | Self::GoalDone => ("5", "rgb(86ee76)"),
            Self::Disconnected | Self::Failed => ("3", "rgb(ff856e)"),
            _ => ("0", "rgb(ffad62)"),
        };
        let message = format!(
            "Codex Native · {} · Ctrl Shift X for Activity",
            self.message().1
        );
        let args = ["hyprctl", "notify", icon, "6500", color, &message];
        let _ = gio::Subprocess::newv(
            &args.map(std::ffi::OsStr::new),
            gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
        );
    }

    fn enabled(self, prefs: &Value, visible: bool) -> bool {
        prefs[self.message().0] != false
            && !(prefs["background"] == true && visible)
            && !snooze::blocks(self, prefs, snooze::now())
    }
}

// Never duplicate a slow, rejected or deliberately silenced notification.
fn no_service(error: &glib::Error) -> bool {
    error.matches(gio::DBusError::ServiceUnknown) || error.matches(gio::DBusError::NameHasNoOwner)
}

// One subscription per shared window, not per notification. The daemon sees
// only generic text and the "default" action. Thread IDs never leave the app.
#[derive(Clone, Default)]
pub(crate) struct Router(Rc<RefCell<Routes>>);

impl Router {
    pub fn forget_web(&self, id: &str) {
        let mut routes = self.0.borrow_mut();
        routes
            .targets
            .retain(|_, target| !target.web || target.id != id);
        let window = routes.history.forget_web(id);
        if routes
            .banner
            .as_ref()
            .is_some_and(|b| routes.history.target(b.serial).is_none())
        {
            routes.banner = None;
        }
        drop(routes);
        if let Some(window) = window {
            window.close()
        }
    }
    pub fn reset(&self) {
        let mut routes = self.0.borrow_mut();
        routes.invalidate();
        routes.mutes = Default::default();
        routes.phone = Default::default();
        let window = routes.history.reset();
        drop(routes);
        if let Some(window) = window {
            window.close();
        }
    }
}

struct Target {
    web: bool,
    id: String,
    token: Option<String>,
}

#[derive(Default)]
struct Routes {
    banner: Option<banner::Banner>,
    history: history::History,
    phone: phone::Feed,
    mutes: mute::Mutes,
    generation: u64,
    targets: HashMap<u32, Target>,
    bus: Option<gio::DBusConnection>,
    listeners: Vec<gio::SignalSubscription>,
}

impl Routes {
    fn invalidate(&mut self) {
        self.banner = None;
        self.generation = self.generation.wrapping_add(1);
        self.targets.clear();
    }

    fn register(&mut self, generation: u64, key: u32, target: Target) {
        if self.generation == generation && key != 0 {
            self.targets.insert(key, target);
        }
    }

    fn signal(&mut self, name: &str, params: &glib::Variant) -> Option<Target> {
        match name {
            "ActionInvoked" => {
                let (key, action) = params.get::<(u32, String)>()?;
                if action == "default" {
                    return self.targets.remove(&key);
                }
            }
            "NotificationClosed" => {
                let (key, _) = params.get::<(u32, u32)>()?;
                self.targets.remove(&key);
            }
            "ActivationToken" => {
                let (key, token) = params.get::<(u32, String)>()?;
                self.targets.get_mut(&key)?.token = Some(token);
            }
            _ => {}
        }
        None
    }

    fn listen(
        registry: &Rc<RefCell<Self>>,
        bus: &gio::DBusConnection,
        tx: Sender,
        window: glib::WeakRef<gtk::ApplicationWindow>,
    ) {
        let mut routes = registry.borrow_mut();
        if routes.bus.as_ref() == Some(bus) {
            return;
        }
        if routes.bus.replace(bus.clone()).is_some() {
            routes.invalidate();
            routes.listeners.clear();
        }
        let weak = Rc::downgrade(registry);
        routes.listeners.push(bus.subscribe_to_signal(
            Some(SERVICE),
            Some(SERVICE),
            None,
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some(registry) = weak.upgrade() else {
                    return;
                };
                let target = registry
                    .borrow_mut()
                    .signal(signal.signal_name, signal.parameters);
                if let Some(target) = target
                    && let Some(window) = window.upgrade()
                {
                    let history = registry.borrow().history.window();
                    if let Some(panel) = history {
                        panel.close();
                    }
                    if let Some(token) = target.token {
                        window.set_startup_id(&token);
                    }
                    emit(&tx, Event::Reveal(target.web, target.id));
                    window.present();
                }
            },
        ));
        // Notification IDs are only unique for the lifetime of a daemon.
        let weak = Rc::downgrade(registry);
        routes.listeners.push(bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(SERVICE),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if let Some((_, old, _)) = signal.parameters.get::<(String, String, String)>()
                    && !old.is_empty()
                    && let Some(routes) = weak.upgrade()
                {
                    routes.borrow_mut().invalidate();
                }
            },
        ));
    }
}
fn file() -> PathBuf {
    glib::user_config_dir().join("codex-native/alerts.json")
}
fn read() -> Value {
    fs::read(file())
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}
fn save(key: &str, value: impl Into<Value>) -> Result<(), String> {
    let mut prefs = read();
    prefs[key] = value.into();
    let path = file();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path.parent().unwrap())
        .map_err(|e| e.to_string())?;
    glib::file_set_contents_full(
        path,
        prefs.to_string().as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )
    .map_err(|e| e.to_string())
}
const HINT: &str = "Changes apply immediately. Message text stays private.";
fn feedback(note: &gtk::Label, saved: bool) {
    if saved {
        note.set_text(HINT);
        note.remove_css_class("error");
    } else {
        note.set_text("Could not save notification settings.");
        note.add_css_class("error");
    }
}
pub fn controls(body: &gtk::Box) {
    let title = crate::ui::label("DESKTOP NOTIFICATIONS", "section");
    title.set_margin_top(10);
    body.append(&title);
    let prefs = read();
    let status = crate::ui::label(HINT, "minor");
    let add_toggle = |key: &'static str, name: &str, default| {
        let toggle = gtk::CheckButton::with_label(name);
        toggle.set_active(prefs[key].as_bool().unwrap_or(default));
        let note = status.clone();
        let reverting = std::cell::Cell::new(false);
        toggle.connect_toggled(move |b| {
            if reverting.get() {
                return;
            }
            let saved = save(key, b.is_active()).is_ok();
            feedback(&note, saved);
            if !saved {
                reverting.set(true);
                b.set_active(!b.is_active());
                reverting.set(false);
            }
        });
        body.append(&toggle);
    };
    add_toggle("questions", "Questions", true);
    add_toggle("approvals", "Permission requests", true);
    add_toggle("results", "Completions, failures and chat limits", true);
    add_toggle(
        "background",
        "Only when this chat is in the background",
        false,
    );
    snooze::controls(body, &status, &prefs);
    add_toggle(
        "allowRequests",
        "Allow questions and requests during a pause",
        false,
    );
    body.append(&status);
}
#[cfg(test)]
mod tests {
    #[test]
    fn notification_wire_format() {
        assert_eq!(
            super::Alert::Done.payload().type_().as_str(),
            "(susssasa{sv}i)"
        );
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;
    fn target(web: bool, id: &str) -> Target {
        Target {
            web,
            id: id.into(),
            token: None,
        }
    }

    #[test]
    fn only_a_missing_service_allows_a_second_delivery_path() {
        let missing = |code| no_service(&glib::Error::new(code, "notify"));
        assert!(missing(gio::DBusError::ServiceUnknown));
        assert!(missing(gio::DBusError::NameHasNoOwner));
        assert!(!missing(gio::DBusError::AccessDenied));
        assert!(!missing(gio::DBusError::NoReply));
        assert!(!missing(gio::DBusError::TimedOut));
    }

    #[test]
    fn background_means_a_different_chat_even_with_an_active_window() {
        let prefs = json!({"background":true,"questions":false});
        assert!(!Alert::Done.enabled(&prefs, true));
        assert!(Alert::Done.enabled(&prefs, false));
        assert!(!Alert::Question.enabled(&prefs, false));
        assert!(Alert::Question.enabled(&json!({}), true));
    }

    #[test]
    fn activation_is_one_shot_and_preserves_service_and_thread() {
        let mut r = Routes::default();
        r.register(0, 3, target(false, "native"));
        r.register(0, 4, target(true, "chat"));
        let click = |k: u32| (k, "default").to_variant();
        assert!(r.signal("ActionInvoked", &click(99)).is_none());
        assert!(
            r.signal("ActionInvoked", &(3u32, "ignore").to_variant())
                .is_none()
        );
        r.signal("ActivationToken", &(4u32, "example").to_variant());
        let hit = r.signal("ActionInvoked", &click(4)).unwrap();
        assert!(hit.web);
        assert_eq!(hit.id, "chat");
        assert_eq!(hit.token.as_deref(), Some("example"));
        assert!(r.signal("ActionInvoked", &click(4)).is_none());
        let hit = r.signal("ActionInvoked", &click(3)).unwrap();
        assert!(!hit.web);
        assert_eq!(hit.id, "native");
        assert!(hit.token.is_none());
    }

    #[test]
    fn dismiss_logout_and_late_replies_cannot_reopen_chats() {
        let mut r = Routes::default();
        r.register(0, 8, target(false, "a"));
        r.signal("NotificationClosed", &(8u32, 2u32).to_variant());
        assert!(r.targets.is_empty());
        r.register(0, 9, target(true, "b"));
        r.invalidate();
        r.register(0, 10, target(false, "c"));
        assert!(r.targets.is_empty());
    }
}
