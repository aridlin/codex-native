// Freedesktop notifications work with independent NON_UNIQUE app windows.
// Keep conversation text, commands, filenames and account data off lock screens.
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const ICON: &str = "io.github.aridlin.CodexNative";

#[derive(Clone, Copy)]
pub enum Alert {
    Question,
    Approval,
    Done,
    Failed,
    Limit,
}
impl Alert {
    fn message(self) -> (&'static str, &'static str, &'static str) {
        match self {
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
            Self::Done => ("results", "Task completed", "Your reply is ready."),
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
    pub fn send(self, window: &gtk::ApplicationWindow) {
        let prefs = read();
        if prefs[self.message().0] == false || (prefs["background"] == true && window.is_active()) {
            return;
        }
        let weak = window.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
                return;
            };
            let Ok(answer) = bus
                .call_future(
                    Some(SERVICE),
                    PATH,
                    SERVICE,
                    "Notify",
                    Some(&self.payload()),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                )
                .await
            else {
                return;
            };
            let Some((id,)) = answer.get::<(u32,)>() else {
                return;
            };
            // Present the original window. Never approve, discard a draft or
            // navigate on behalf of the notification daemon.
            let listener = bus.subscribe_to_signal(
                Some(SERVICE),
                Some(SERVICE),
                Some("ActionInvoked"),
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |s| {
                    if let Some((key, action)) = s.parameters.get::<(u32, String)>()
                        && key == id
                        && action == "default"
                        && let Some(w) = weak.upgrade()
                    {
                        w.present();
                    }
                },
            );
            glib::timeout_add_local_once(Duration::from_secs(300), move || drop(listener));
        });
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
fn save(key: &str, enabled: bool) -> Result<(), String> {
    let mut prefs = read();
    prefs[key] = json!(enabled);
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
pub fn controls(body: &gtk::Box) {
    let title = crate::ui::label("DESKTOP NOTIFICATIONS", "section");
    title.set_margin_top(10);
    body.append(&title);
    let prefs = read();
    let status = crate::ui::label(
        "Changes apply immediately. Message text stays private.",
        "minor",
    );
    for (key, name, default) in [
        ("questions", "Questions", true),
        ("approvals", "Permission requests", true),
        ("results", "Completions, failures and chat limits", true),
        (
            "background",
            "Only when this window is in the background",
            false,
        ),
    ] {
        let toggle = gtk::CheckButton::with_label(name);
        toggle.set_active(prefs[key].as_bool().unwrap_or(default));
        let note = status.clone();
        toggle.connect_toggled(move |b| {
            if save(key, b.is_active()).is_err() {
                note.set_text("Could not save notification settings.");
                note.add_css_class("error");
            }
        });
        body.append(&toggle);
    }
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
