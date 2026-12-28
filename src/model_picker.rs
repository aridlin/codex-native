//! Separate saved composer defaults from changes to one running turn.
//! A successful turn/settings/update only affects subsequent inference steps.
use crate::{
    Client, Event, Phase, Request, emit,
    press::{self, Style},
    transcript::{items, string},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::rc::Rc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    model: String,
    effort: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    Composer(u64),
    Running { thread: String, turn: String },
}
pub enum Action {
    Open,
    Apply(Scope, Choice),
    Timeout(u64),
}
#[derive(Default)]
pub struct State {
    dialog: glib::WeakRef<gtk::Window>,
    applied: Option<Choice>,
    pending: Option<u64>,
}
impl State {
    pub fn close(&mut self) {
        if let Some(window) = self.dialog.upgrade() {
            window.close();
        }
        self.dialog.set(None);
    }
    pub fn reset(&mut self) {
        self.close();
        self.pending = None;
        self.applied = None;
    }
    pub fn current(&self) -> Option<(&str, &str)> {
        self.applied
            .as_ref()
            .map(|s| (s.model.as_str(), s.effort.as_str()))
    }
}

pub struct Change {
    token: u64,
    scope: Scope,
    choice: Choice,
}
fn effort_id(option: &Value) -> &str {
    string(&option["reasoningEffort"])
}
fn efforts(model: &Value) -> &[Value] {
    items(&model["supportedReasoningEfforts"])
}
fn model_at(models: &[Value], id: &str) -> Option<usize> {
    models
        .iter()
        .position(|m| !id.is_empty() && m["model"] == id)
}
fn valid(choice: &Choice, models: &[Value]) -> bool {
    if choice.model.is_empty() {
        return choice.effort.is_empty();
    }
    model_at(models, &choice.model).is_some_and(|i| {
        choice.effort.is_empty()
            || efforts(&models[i])
                .iter()
                .any(|e| effort_id(e) == choice.effort)
    })
}
fn params(scope: &Scope, current: &Choice, choice: &Choice, models: &[Value]) -> Option<Value> {
    let Scope::Running { thread, turn } = scope else {
        return None;
    };
    if thread.is_empty() || turn.is_empty() || choice.model.is_empty() || !valid(choice, models) {
        return None;
    }
    let mut args = json!({"threadId":thread,"turnId":turn});
    let switched = current.model != choice.model;
    if switched {
        args["model"] = json!(choice.model);
    }
    if !choice.effort.is_empty() && (switched || current.effort != choice.effort) {
        args["effort"] = json!(choice.effort);
    } else if !switched {
        return None;
    }
    Some(args)
}
fn outcome(reply: &Value) -> Result<(), &'static str> {
    if reply["error"].is_null() {
        return match reply["result"]["status"].as_str() {
            Some("applied") => Ok(()),
            Some("targetUnavailable") => {
                Err("That turn has ended. Your saved settings are unchanged.")
            }
            _ => Err("Codex did not confirm the change. Check this turn before retrying."),
        };
    }
    // Never echo server paths, prompts or raw provider errors in the dialog.
    let msg = string(&reply["error"]["message"]);
    if msg.contains("step_model_switching") || reply["error"]["code"] == -32601 {
        Err("This server or session does not support live model changes.")
    } else if msg.contains("fallback metadata") {
        Err("Live changes require a model in the server catalog. Choose one before sending.")
    } else {
        Err("Codex rejected this change. Try another model or adjust reasoning only.")
    }
}

impl Client {
    fn picker_scope(&self) -> Option<Scope> {
        if self.web.active || !self.ready {
            return None;
        }
        match self.active.phase {
            Phase::Idle if !self.branching_current() => {
                Some(Scope::Composer(self.tasks.navigation))
            }
            Phase::Running
                if !self.active.incoming
                    && !self.active.compacting
                    && self.active.handoff.is_none()
                    && self.active.code_review.is_none()
                    && !self.blocked() =>
            {
                Some(Scope::Running {
                    thread: self.active.id.clone()?,
                    turn: self.active.turn.clone()?,
                })
            }
            _ => None,
        }
    }
    fn picker_selection(&self, live: bool) -> Choice {
        if live && let Some(s) = self.active.picker.applied.as_ref() {
            return s.clone();
        }
        let model = self
            .model()
            .and_then(|m| m["model"].as_str())
            .unwrap_or_else(|| if live { &self.active.active_model } else { "" });
        Choice {
            model: model.to_owned(),
            effort: self
                .active
                .efforts
                .get((self.ui.effort.selected() as usize).wrapping_sub(1))
                .cloned()
                .unwrap_or_default(),
        }
    }
    pub fn picker_sync(&self) {
        let button = &self.ui.live_model;
        let running = self.active.phase == Phase::Running
            && !self.active.incoming
            && !self.active.compacting
            && self.active.code_review.is_none();
        button.set_visible(running);
        self.ui.plan.set_visible(!running);
        if !running {
            return;
        }
        let s = &self.active.picker;
        let pending = s.pending.is_some();
        button.set_sensitive(
            !pending
                && self.ready
                && self.active.handoff.is_none()
                && !self.models.is_empty()
                && !self.blocked(),
        );
        let title = if pending {
            "Applying…"
        } else if s.applied.is_some() {
            "Model •"
        } else {
            "Model"
        };
        if self.ui.live_model_caption.text() != title {
            self.ui.live_model_caption.set_text(title);
        }
        if let Some((model, effort)) = s.current() {
            button.add_css_class("live-changed");
            button.set_tooltip_text(Some(&format!(
                "This turn · {model}  {effort}  ·  Ctrl+Shift+I"
            )));
        } else {
            button.remove_css_class("live-changed");
            button.set_tooltip_text(Some(
                "Change the model or reasoning for this turn  ·  Ctrl+Shift+I",
            ));
        }
    }
    pub(crate) fn phone_picker(&self) -> Value {
        let scope = self.picker_scope();
        let live = matches!(scope, Some(Scope::Running { .. }));
        let current = self.picker_selection(live);
        json!({"model":current.model,"effort":current.effort,"live":live,
            "available":scope.is_some() && self.active.picker.pending.is_none() && !self.models.is_empty(),
            "pending":self.active.picker.pending.is_some(),
            "choices":self.models.iter().map(|m|json!({
                "id":m["model"],"name":m["displayName"].as_str().unwrap_or(string(&m["model"])),
                "efforts":efforts(m).iter().map(effort_id).filter(|s|!s.is_empty()).collect::<Vec<_>>()
            })).collect::<Vec<_>>()})
    }
    pub(crate) fn phone_apply_model(&mut self, req: &Value) -> Result<(), &'static str> {
        let scope = self.picker_scope().ok_or("Model settings unavailable")?;
        let live = matches!(scope, Scope::Running { .. });
        let current = self.picker_selection(live);
        let choice = Choice {
            model: req["model"].as_str().ok_or("Choose a model")?.to_owned(),
            effort: req["effort"].as_str().ok_or("Choose reasoning")?.to_owned(),
        };
        if self.active.picker.pending.is_some()
            || !valid(&choice, &self.models)
            || req["turn"] != self.active.turn.as_deref().unwrap_or("")
            || req["previousModel"] != current.model
            || req["previousEffort"] != current.effort
        {
            return Err("Chat settings changed. Open the picker again.");
        }
        if current == choice {
            return Ok(());
        }
        if live && params(&scope, &current, &choice, &self.models).is_none() {
            return Err("Choose a specific model or reasoning level for this turn");
        }
        self.picker_dispatch(Action::Apply(scope, choice), true);
        Ok(())
    }
    pub fn picker_action(&mut self, action: Action) {
        self.picker_dispatch(action, false)
    }
    fn picker_dispatch(&mut self, action: Action, phone: bool) {
        if let Action::Timeout(n) = action {
            if self.active.picker.pending == Some(n) {
                self.active.picker.pending = None;
                self.ui.message(
                    "No confirmation from Codex. The turn may still use the requested settings.",
                    true,
                );
            }
            return;
        }
        if !phone && !self.visible_page() {
            return;
        }
        let Some(scope) = self.picker_scope() else {
            self.ui
                .message("Model settings are unavailable for this task.", true);
            return;
        };
        if self.active.picker.pending.is_some() {
            self.ui
                .message("Waiting for Codex to confirm the previous change…", false);
            return;
        }
        let live = matches!(scope, Scope::Running { .. });
        let current = self.picker_selection(live);
        match action {
            Action::Open => {
                if self.models.is_empty() {
                    self.ui
                        .message("No selectable models were returned by Codex.", true);
                    return;
                }
                if let Some(w) = self
                    .active
                    .picker
                    .dialog
                    .upgrade()
                    .filter(|w| w.is_visible())
                {
                    w.present();
                    return;
                }
                let window = dialog(self, scope, current);
                self.active.picker.dialog.set(Some(&window));
                window.present();
            }
            Action::Apply(target, choice) if target == scope && valid(&choice, &self.models) => {
                if !live {
                    let selected =
                        model_at(&self.models, &choice.model).map_or(0, |i| i as u32 + 1);
                    self.ui.set_choice(&self.ui.model, None, selected);
                    self.efforts();
                    let effort = self
                        .active
                        .efforts
                        .iter()
                        .position(|s| *s == choice.effort)
                        .map_or(0, |i| i as u32 + 1);
                    self.ui.set_choice(&self.ui.effort, None, effort);
                    self.ui.message("Composer settings updated", false);
                    self.preferences_changed();
                    if !phone {
                        self.ui.prompt.grab_focus();
                    }
                    return;
                }
                let Some(args) = params(&scope, &current, &choice, &self.models) else {
                    return;
                };
                let token = self.serial + 1;
                self.active.picker.pending = Some(token);
                self.request(
                    Request::Adjust(Change {
                        token,
                        scope,
                        choice,
                    }),
                    "turn/settings/update",
                    args,
                );
                let tx = self.active.tx.clone();
                glib::timeout_add_seconds_local_once(15, move || {
                    emit(&tx, Event::Adjust(Action::Timeout(token)))
                });
                self.ui.message("Applying settings to this turn…", false);
            }
            _ => self
                .ui
                .message("Chat or model changed. Reopen model settings.", true),
        }
    }
    pub fn picker_reply(&mut self, change: Change, v: &Value) {
        if self.active.picker.pending != Some(change.token) {
            return;
        }
        self.active.picker.pending = None;
        if self.picker_scope().as_ref() != Some(&change.scope) {
            return;
        }
        match outcome(v) {
            Ok(()) => {
                let c = change.choice;
                self.ui.message(
                    &format!(
                        "This turn only  ·  {}  {}  ·  Applies from the next model call",
                        c.model, c.effort
                    ),
                    false,
                );
                self.active.picker.applied = Some(c);
            }
            Err(msg) => self.ui.message(msg, true),
        }
    }
}

fn short(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}
fn info(text: &str) -> gtk::Label {
    let l = ui::label(text, "minor");
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(55);
    l.set_lines(3);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}
fn action(text: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}
fn dialog(c: &Client, scope: Scope, current: Choice) -> gtk::Window {
    let live = matches!(scope, Scope::Running { .. });
    let window = gtk::Window::builder()
        .title("Model and reasoning")
        .modal(true)
        .destroy_with_parent(true)
        .transient_for(&c.ui.window)
        .default_width(514)
        .build();
    let body = gtk::Box::new(V, 12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    let heading = if live {
        "MODEL   /   THIS TURN ONLY"
    } else {
        "MODEL   /   COMPOSER"
    };
    body.append(&ui::label(heading, "section"));
    let hint = info(if live {
        "Changes apply from the next model call in this turn. Your saved model and queued messages stay unchanged."
    } else {
        "Save a model for the composer and new chats. Codex Native remembers a reasoning level for each model."
    });
    body.append(&hint);
    let fields = gtk::Box::new(V, 7);
    fields.set_margin_start(15);
    fields.set_margin_end(21);
    fields.set_margin_top(14);
    fields.set_margin_bottom(14);
    let models = Rc::new(c.models.clone());
    let saved: Vec<u32> = models
        .iter()
        .map(|m| {
            let opts: Vec<String> = efforts(m).iter().map(|e| effort_id(e).to_owned()).collect();
            c.active.composer.effort_index(string(&m["model"]), &opts)
        })
        .collect();
    let mut names = vec![
        if live {
            "Keep current model"
        } else {
            "Default model"
        }
        .to_owned(),
    ];
    names.extend(models.iter().map(|m| {
        let display = string(&m["displayName"]);
        short(if display.is_empty() {
            string(&m["model"])
        } else {
            display
        })
    }));
    let selector =
        gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    selector.set_selected(model_at(&models, &current.model).map_or(0, |i| i as u32 + 1));
    selector.set_enable_search(true);
    selector.set_expression(Some(&gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<gtk::Expression>,
        "string",
    )));
    selector.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    let detail = info("");
    let effort = gtk::DropDown::from_strings(&["Default"]);
    let why = info("");
    for (name, widget, description) in [("MODEL", &selector, &detail), ("REASONING", &effort, &why)]
    {
        let row = gtk::Box::new(H, 10);
        let title = ui::label(name, "section");
        title.set_width_chars(11);
        row.append(&title);
        let plate = press::plate(widget, widget, Style::Field);
        plate.set_hexpand(true);
        row.append(&plate);
        fields.append(&row);
        fields.append(description);
    }
    body.append(&press::plate(&fields, &fields, Style::Panel));
    let buttons = gtk::Box::new(H, 8);
    let cancel = action("CANCEL", Style::Key);
    let apply = action(if live { "APPLY TO TURN" } else { "SAVE" }, Style::Primary);
    let note = info(if live {
        "No restart or resend"
    } else {
        "Saved on this device"
    });
    note.set_hexpand(true);
    buttons.append(&note);
    buttons.append(&cancel);
    buttons.append(&apply);
    body.append(&buttons);
    window.set_child(Some(&body));

    let update = {
        let prior = current.clone();
        let models = models.clone();
        let effort = effort.downgrade();
        move |menu: &gtk::DropDown| {
            let Some(effort) = effort.upgrade() else {
                return;
            };
            let index = (menu.selected() as usize).wrapping_sub(1);
            let mut labels = vec!["Default".to_owned()];
            let mut chosen = 0;
            if let Some(model) = models.get(index) {
                let desc = string(&model["description"]);
                let name = string(&model["model"]);
                detail.set_text(&if desc.is_empty() {
                    short(name)
                } else {
                    short(desc)
                });
                let same = prior.model == name;
                let options = efforts(model);
                if live {
                    labels[0] = "Keep current level".into();
                }
                let preset = string(&model["defaultReasoningEffort"]);
                for option in options {
                    let e = effort_id(option);
                    labels.push(if e == preset {
                        format!("{}  ·  recommended", short(e))
                    } else {
                        short(e)
                    });
                    if (same && prior.effort == e) || (!same && live && e == preset) {
                        chosen = labels.len() as u32 - 1;
                    }
                }
                if !live && !same {
                    chosen = saved[index];
                }
            } else {
                detail.set_text(if live {
                    "Select a listed model to change this turn."
                } else {
                    "Use the model configured for the Codex session."
                });
            }
            effort.set_sensitive(labels.len() > 1);
            let refs = labels.iter().map(String::as_str).collect::<Vec<_>>();
            effort.set_model(Some(&gtk::StringList::new(&refs)));
            effort.set_selected(chosen);
        }
    };
    let choice = {
        let models = models.clone();
        let selector = selector.downgrade();
        let effort = effort.downgrade();
        Rc::new(move || {
            let i = (selector.upgrade()?.selected() as usize).wrapping_sub(1);
            let level = (effort.upgrade()?.selected() as usize).wrapping_sub(1);
            if let Some(m) = models.get(i) {
                let value = efforts(m).get(level);
                let text = value.map(|e| string(&e["description"])).unwrap_or_default();
                let picked = Choice {
                    model: string(&m["model"]).to_owned(),
                    effort: value.map(effort_id).unwrap_or_default().into(),
                };
                Some((picked, short(text)))
            } else {
                Some((Choice::default(), String::new()))
            }
        })
    };
    let refresh = {
        let choice = choice.clone();
        let target = scope.clone();
        let apply = apply.downgrade();
        Rc::new(move || {
            let Some((picked, text)) = choice() else {
                return;
            };
            let enabled = if live {
                params(&target, &current, &picked, &models).is_some()
            } else {
                valid(&picked, &models)
            };
            if let Some(b) = apply.upgrade() {
                b.set_sensitive(enabled);
            }
            why.set_text(if !text.is_empty() {
                &text
            } else if live {
                "Choose a level to override the current effort."
            } else {
                "Use the session setting or select a specific level."
            });
        })
    };
    update(&selector);
    refresh();
    let check = refresh.clone();
    selector.connect_selected_notify(move |menu| {
        update(menu);
        check()
    });
    effort.connect_selected_notify(move |_| refresh());
    let tx = c.active.tx.clone();
    let weak = window.downgrade();
    apply.connect_clicked(move |_| {
        if let (Some(w), Some((picked, _))) = (weak.upgrade(), choice()) {
            w.close();
            emit(&tx, Event::Adjust(Action::Apply(scope.clone(), picked)));
        }
    });
    let weak = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    let weak = window.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    selector.grab_focus();
    window
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Scope {
        Scope::Running {
            thread: "local".into(),
            turn: "step".into(),
        }
    }
    fn choice(name: &str, level: &str) -> Choice {
        Choice {
            model: name.into(),
            effort: level.into(),
        }
    }
    fn models() -> Vec<Value> {
        ["a","b"].iter().map(|name| json!({"model":name,"supportedReasoningEfforts":[{"reasoningEffort":"high"},{"reasoningEffort":"low"}]})).collect()
    }
    #[test]
    fn only_send_the_fields_the_user_changes() {
        let start = choice("a", "low");
        let models = models();
        assert_eq!(
            params(&scope(), &start, &choice("a", "high"), &models),
            Some(json!({"threadId":"local","turnId":"step","effort":"high"}))
        );
        assert_eq!(
            params(&scope(), &start, &choice("b", "low"), &models),
            Some(json!({"threadId":"local","turnId":"step","effort":"low","model":"b"}))
        );
        assert_eq!(
            params(&scope(), &start, &choice("b", ""), &models),
            Some(json!({"threadId":"local","turnId":"step","model":"b"}))
        );
        assert_eq!(params(&scope(), &start, &start, &models), None);
    }
    #[test]
    fn composer_or_unknown_choices_never_issue_updates() {
        let now = choice("a", "medium");
        for pick in [
            choice("b", "invalid"),
            choice("", "high"),
            choice("unknown", "high"),
            Choice::default(),
        ] {
            assert!(params(&scope(), &now, &pick, &models()).is_none());
        }
        assert!(params(&Scope::Composer(42), &now, &choice("b", "high"), &models()).is_none());
        assert!(valid(&Choice::default(), &models()));
    }
    #[test]
    fn only_an_applied_response_confirms_change() {
        for value in [
            json!({"result":{"status":"targetUnavailable"}}),
            json!({"error":{"message":"private details"}}),
            json!({}),
            json!({"result":{"status":"applied"},"error":{}}),
        ] {
            assert!(!outcome(&value).unwrap_err().contains("private"));
        }
        assert!(outcome(&json!({"result":{"status":"applied"}})).is_ok());
    }
}
