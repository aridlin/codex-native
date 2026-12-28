//! A local deadline only affects delivery. Activity and unread state remain
//! intact, and missed banners are never replayed when the pause expires.
use super::{Alert, feedback, read, save};
use crate::{press::Style, questions::action, ui};
use gtk::{Orientation::Horizontal, glib, prelude::*};
use serde_json::Value;

const DURATIONS: [(&str, i64); 4] = [("15 min", 15), ("1 h", 60), ("4 h", 240), ("8 h", 480)];
const DEADLINE: &str = "pauseUntil";

pub(super) fn now() -> i64 {
    glib::real_time() / 1_000_000
}

fn until(prefs: &Value, time: i64) -> Option<i64> {
    let end = prefs[DEADLINE].as_i64()?;
    // A corrupted timestamp must not silence the desktop indefinitely.
    (end > time && end <= time.saturating_add(8 * 3600)).then_some(end)
}

pub(super) fn blocks(alert: Alert, prefs: &Value, time: i64) -> bool {
    until(prefs, time).is_some()
        && !(prefs["allowRequests"] == true && matches!(alert, Alert::Question | Alert::Approval))
}

fn show(stack: &gtk::Stack, label: &gtk::Label, deadline: Option<i64>) {
    if let Some(end) = deadline
        && let Ok(local) = glib::DateTime::from_unix_local(end)
        && let Ok(text) = local.format("%a %H:%M:%S")
    {
        label.set_text(&format!("Paused until {text}"));
        stack.set_visible_child_name("paused");
    } else {
        stack.set_visible_child_name("ready");
    }
}

pub(super) fn controls(body: &gtk::Box, status: &gtk::Label, prefs: &Value) {
    let stack = gtk::Stack::new();
    stack.set_margin_top(5);
    let options = gtk::Box::new(Horizontal, 6);
    let title = ui::label("PAUSE FOR", "section");
    title.set_hexpand(true);
    options.append(&title);
    stack.add_named(&options, Some("ready"));
    let active = gtk::Box::new(Horizontal, 6);
    let label = ui::label("", "title");
    label.set_hexpand(true);
    active.append(&label);
    stack.add_named(&active, Some("paused"));

    for (name, minutes) in DURATIONS.into_iter().chain([("Resume now", 0)]) {
        let resume = minutes == 0;
        let button = action(name, if resume { Style::Primary } else { Style::Key });
        let tip = if resume {
            "End the pause. Earlier notifications stay in Activity.".to_owned()
        } else {
            format!("Pause desktop notifications for {minutes} minutes")
        };
        button.set_tooltip_text(Some(&tip));
        button.update_property(&[gtk::accessible::Property::Label(&tip)]);
        let weak = stack.downgrade();
        let badge = label.clone();
        let note = status.clone();
        button.connect_clicked(move |_| {
            let Some(view) = weak.upgrade() else { return };
            let time = now();
            let end = (!resume).then_some(time + minutes * 60);
            let saved = save(DEADLINE, end).is_ok();
            feedback(&note, saved);
            if saved {
                show(&view, &badge, end);
            }
        });
        if resume {
            active.append(&button);
        } else {
            options.append(&button);
        }
    }
    show(&stack, &label, until(prefs, now()));
    body.append(&stack);

    // Stay accurate during suspend, clock changes and edits by other windows.
    // No application-wide timer is needed when Settings is closed.
    let weak = stack.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(view) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if view.is_mapped() {
            show(&view, &label, until(&read(), now()));
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_or_invalid_preferences_never_silence_notifications() {
        for p in [
            json!({}),
            json!({"pauseUntil":null}),
            json!({"pauseUntil":"later"}),
            json!({"pauseUntil":-1}),
            json!({"pauseUntil":i64::MAX}),
        ] {
            assert_eq!(until(&p, 100), None);
        }
    }

    #[test]
    fn requests_only_are_optional_and_expiry_is_exact() {
        let mut prefs = json!({"pauseUntil":100 + 8 * 3600});
        for alert in [Alert::Question, Alert::Approval, Alert::Done, Alert::Failed] {
            assert!(blocks(alert, &prefs, 100));
        }
        prefs["allowRequests"] = json!(true);
        for alert in [Alert::Question, Alert::Approval] {
            assert!(!blocks(alert, &prefs, 100));
        }
        for alert in [
            Alert::Denied,
            Alert::Done,
            Alert::Limit,
            Alert::GoalDone,
            Alert::GoalBlocked,
            Alert::GoalLimit,
            Alert::Disconnected,
            Alert::Failed,
        ] {
            assert!(blocks(alert, &prefs, 28899));
            assert!(!blocks(alert, &prefs, 28900));
        }
    }

    #[test]
    fn exceptions_respect_category_and_background_filters() {
        let prefs = json!({"pauseUntil":now()+3600,"allowRequests":true,"questions":false,"background":true});
        assert!(!Alert::Done.enabled(&prefs, false));
        assert!(!Alert::Question.enabled(&prefs, false));
        assert!(!Alert::Approval.enabled(&prefs, true));
        assert!(Alert::Approval.enabled(&prefs, false));
    }
}
