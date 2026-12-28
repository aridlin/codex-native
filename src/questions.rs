// A question is answered on its own JSON-RPC request, never as a new turn
// or an approval. Controls belong to a single request and live only in GTK.
use crate::{
    Event, Sender, emit, press,
    transcript::{items, string},
    ui,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    prelude::*,
};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};

pub struct Questions {
    pane: gtk::Box,
    // Keep the correct negative response alongside each request. Forms and
    // Codex questions share a queue, but their wire replies are different.
    requests: VecDeque<(Value, gtk::Box, Value)>,
    tx: Sender,
}
fn response(pairs: impl IntoIterator<Item = (String, String)>) -> Option<Value> {
    let mut answers = serde_json::Map::new();
    for (id, answer) in pairs {
        if id.is_empty() || answer.trim().is_empty() || answers.contains_key(&id) {
            return None;
        }
        answers.insert(id, json!({"answers":[answer]}));
    }
    (!answers.is_empty()).then(|| json!({"answers":answers}))
}
pub fn skip() -> Value {
    json!({"answers":{}})
}
pub(crate) fn wrap(s: &str, style: &str) -> gtk::Label {
    let l = ui::label(&s.replace('\0', "�"), style);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_width_chars(1);
    l.set_hexpand(true);
    l
}
pub(crate) fn action(text: &str, style: press::Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}
impl Questions {
    pub fn new(tx: &Sender) -> Self {
        let pane = gtk::Box::new(Vertical, 0);
        pane.add_css_class("questions");
        pane.set_visible(false);
        Self {
            pane,
            requests: VecDeque::new(),
            tx: tx.clone(),
        }
    }
    pub fn widget(&self) -> &gtk::Box {
        &self.pane
    }
    pub fn elicit(&mut self, req: &Value, p: &Value) -> bool {
        if self.requests.iter().any(|(id, ..)| id == req) {
            return true;
        }
        if self.requests.len() >= 8 {
            return false;
        }
        let Some(panel) = crate::elicitation::panel(&self.tx, req, p) else {
            return false;
        };
        self.requests
            .push_back((req.clone(), panel, crate::elicitation::cancel()));
        self.show_next();
        true
    }
    pub fn ask(&mut self, req: &Value, p: &Value) -> bool {
        if self.requests.iter().any(|(id, ..)| id == req) {
            return true;
        }
        let qs = items(&p["questions"]);
        let mut ids = HashSet::new();
        if qs.is_empty()
            || qs.iter().any(|q| {
                let id = string(&q["id"]);
                id.is_empty() || !ids.insert(id) || string(&q["question"]).is_empty()
            })
        {
            return false;
        }
        let panel = gtk::Box::new(Vertical, 6);
        let body = gtk::Box::new(Vertical, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&body)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(145)
            .propagate_natural_height(true)
            .build();
        panel.append(&scroll);
        let mut fields = Vec::new();
        let touched = std::rc::Rc::new(std::cell::Cell::new(false));
        for (i, q) in qs.iter().enumerate() {
            let header = string(&q["header"]);
            let title = if header.is_empty() {
                "Question"
            } else {
                header
            };
            body.append(&wrap(
                &format!("{:02} / {:02}   ·   {}", i + 1, qs.len(), title),
                "section",
            ));
            let question = wrap(string(&q["question"]), "title");
            question.set_selectable(true);
            body.append(&question);
            let field = gtk::Entry::new();
            field.set_hexpand(true);
            field.set_max_length(16384);
            field.set_placeholder_text(Some(if q["isSecret"] == true {
                gtk::prelude::EntryExt::set_visibility(&field, false);
                "Masked answer · sends to Codex"
            } else if items(&q["options"]).is_empty() {
                "Type an answer"
            } else {
                "Choose above or type your own answer"
            }));
            question.set_mnemonic_widget(Some(&field));
            for option in items(&q["options"]) {
                let label = string(&option["label"]);
                if label.is_empty() || label.contains('\0') {
                    continue;
                }
                let choose = gtk::Button::new();
                choose.add_css_class("answer-option");
                let line = gtk::Box::new(Horizontal, 8);
                let name = wrap(label, "answer-name");
                name.set_hexpand(false);
                name.set_width_chars(-1);
                name.set_max_width_chars(31);
                line.append(&name);
                line.append(&wrap(string(&option["description"]), "minor"));
                choose.set_child(Some(&line));
                let value = label.to_owned();
                let edit = field.clone();
                choose.connect_clicked(move |_| {
                    edit.set_text(&value);
                    edit.set_position(-1);
                });
                let weak = choose.downgrade();
                let expected = label.to_owned();
                field.connect_changed(move |f| {
                    if let Some(b) = weak.upgrade() {
                        if f.text().as_str() == expected {
                            b.add_css_class("picked")
                        } else {
                            b.remove_css_class("picked")
                        }
                    }
                });
                body.append(&choose);
            }
            let interacted = touched.clone();
            field.connect_changed(move |f| {
                if !f.text().is_empty() {
                    interacted.set(true);
                }
            });
            body.append(&field);
            fields.push((string(&q["id"]).to_owned(), field));
        }
        let buttons = gtk::Box::new(Horizontal, 6);
        let note = ui::short(if p["isBlocking"] == false {
            "Skip if untouched in 30s"
        } else {
            "Codex is waiting for your answer"
        });
        note.add_css_class("minor");
        // Some server builds wait on optional requests until a client replies.
        // Never invent an answer or discard a response the user has started.
        if p["isBlocking"] == false {
            let tx = self.tx.clone();
            let id = req.clone();
            let weak = note.downgrade();
            let started = std::time::Instant::now();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
                use gtk::glib::ControlFlow;
                let Some(status) = weak.upgrade() else {
                    return ControlFlow::Break;
                };
                if touched.get() {
                    status.set_text("Ready when you are");
                    return ControlFlow::Break;
                }
                let left = 30u64.saturating_sub(started.elapsed().as_secs());
                if left == 0 {
                    emit(&tx, Event::Answer(id.clone(), skip()));
                    return ControlFlow::Break;
                }
                status.set_text(&format!("Skip if untouched in {left}s"));
                ControlFlow::Continue
            });
        }
        buttons.append(&note);
        let pass = action("SKIP", press::Style::Key);
        let tx = self.tx.clone();
        let id = req.clone();
        pass.connect_clicked(move |_| emit(&tx, Event::Answer(id.clone(), skip())));
        buttons.append(&pass);
        let submit = action(
            if qs.len() == 1 {
                "ANSWER"
            } else {
                "SEND ANSWERS"
            },
            press::Style::Primary,
        );
        submit.set_sensitive(false);
        let inputs = fields
            .iter()
            .map(|(_, e)| e.downgrade())
            .collect::<Vec<_>>();
        let check = std::rc::Rc::new(inputs);
        for (_, field) in &fields {
            let check = check.clone();
            let button = submit.downgrade();
            field.connect_changed(move |_| {
                if let Some(b) = button.upgrade() {
                    b.set_sensitive(
                        check
                            .iter()
                            .all(|w| w.upgrade().is_some_and(|e| !e.text().trim().is_empty())),
                    );
                }
            });
        }
        let tx = self.tx.clone();
        let id = req.clone();
        submit.connect_clicked(move |_| {
            if let Some(result) = response(
                fields
                    .iter()
                    .map(|(k, f)| (k.clone(), f.text().to_string())),
            ) {
                emit(&tx, Event::Answer(id.clone(), result));
            }
        });
        buttons.append(&submit);
        panel.append(&buttons);
        self.requests.push_back((req.clone(), panel, skip()));
        self.show_next();
        true
    }
    fn show_next(&self) {
        if let Some((_, widget, _)) = self.requests.front() {
            if self.pane.first_child().is_none() {
                self.pane.append(widget);
            }
            self.pane.set_visible(true);
        } else {
            self.pane.set_visible(false);
        }
    }
    pub fn resolve(&mut self, id: &Value) -> bool {
        let Some(n) = self.requests.iter().position(|(key, ..)| key == id) else {
            return false;
        };
        let (_, widget, _) = self.requests.remove(n).unwrap();
        if n == 0 {
            self.pane.remove(&widget);
            self.show_next();
        }
        true
    }
    pub fn drain(&mut self) -> Vec<(Value, Value)> {
        if let Some(w) = self.pane.first_child() {
            self.pane.remove(&w);
        }
        self.pane.set_visible(false);
        self.requests
            .drain(..)
            .map(|(id, _, fallback)| (id, fallback))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answer_by_id_including_custom_text() {
        assert_eq!(
            response([
                ("style".into(), "Short".into()),
                ("details".into(), "żółć".into())
            ]),
            Some(json!({"answers":{"style":{"answers":["Short"]},"details":{"answers":["żółć"]}}}))
        );
        assert_eq!(skip(), json!({"answers":{}}));
    }
    #[test]
    fn no_partial_or_duplicate_submission() {
        assert!(response([("a".into(), "  ".into())]).is_none());
        assert!(response([("a".into(), "one".into()), ("a".into(), "two".into())]).is_none());
    }
}
