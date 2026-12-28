// A question is answered on its own JSON-RPC request, never as a new turn
// or an approval. Controls belong to a single request and live only in GTK.
mod editor;
use crate::{
    Event, Sender, emit, icons, press,
    transcript::{items, string},
    ui,
};
use editor::{Editor, LIMIT};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    rc::Rc,
};

pub struct Questions {
    pane: gtk::Box,
    // Keep the correct negative response alongside each request. Forms and
    // Codex questions share a queue, but their wire replies are different.
    requests: VecDeque<Request>,
    tx: Sender,
}
struct Request {
    id: Value,
    panel: gtk::Box,
    fallback: Value,
    form: Option<Rc<Form>>,
}
struct Field {
    id: String,
    question: gtk::Label,
    edit: Editor,
    options: Vec<(gtk::Button, String)>,
}

// Each question owns a separate entry and scroll position. Changing pages
// never reconstructs an answer from a label or changes focus in another chat.
struct Form {
    stack: gtk::Stack,
    fields: Vec<Field>,
    index: Cell<usize>,
    previous: gtk::Button,
    next: gtk::Button,
    review_label: gtk::Label,
    submit: gtk::Button,
    note: gtk::Label,
    waiting: Cell<bool>,
}
fn enter_target(index: usize, ready: &[bool]) -> Option<usize> {
    if !ready[index] {
        return Some(index);
    }
    if index + 1 < ready.len() {
        return Some(index + 1);
    }
    ready.iter().position(|answered| !answered)
}
impl Form {
    fn ready(&self) -> Vec<bool> {
        self.fields.iter().map(|f| f.edit.ready()).collect()
    }
    fn focus(&self) -> bool {
        if self.reviewing() {
            self.show(self.index.get());
            return true;
        }
        self.fields[self.index.get()].edit.focus()
    }
    fn refresh(&self) {
        let n = self.fields.len();
        let current = self.index.get();
        let review = self.reviewing();
        self.review_label
            .set_text(if review { "BACK" } else { "REVIEW" });
        for (button, enabled) in [(&self.previous, current > 0), (&self.next, current + 1 < n)] {
            button.set_visible(!review);
            button.set_sensitive(enabled);
            button.set_opacity(if enabled { 1.0 } else { 0.4 });
        }
        let count = self.ready().into_iter().filter(|v| *v).count();
        self.submit.set_sensitive(count == n);
        if self.waiting.get() {
            return;
        }
        let multiline = matches!(self.fields[current].edit, Editor::Text(_));
        if review {
            self.note.set_text(&format!(
                "{count} of {n} answered   ·   Select a row to edit"
            ));
        } else if n > 1 {
            let hint = if multiline {
                "Shift Enter for a new line"
            } else {
                "Alt ← → to switch"
            };
            self.note
                .set_text(&format!("{count} of {n} answered   ·   {hint}"));
        } else if multiline {
            self.note.set_text(if count > 0 {
                "Enter to answer   ·   Shift Enter for a new line"
            } else {
                "Ctrl Shift A to focus   ·   Shift Enter for a new line"
            });
        } else if count > 0 {
            self.note.set_text("Enter to answer");
        } else {
            self.note.set_text("Ctrl Shift A to focus your answer");
        }
    }
    fn show(&self, index: usize) {
        if index >= self.fields.len() {
            return;
        }
        self.waiting.set(false);
        self.index.set(index);
        self.stack.set_visible_child_name(&index.to_string());
        if let Some(review) = self.stack.child_by_name("review") {
            self.stack.remove(&review);
        }
        self.refresh();
        self.fields[index].edit.focus();
        // GtkStack may transiently focus and select the question on a page
        // change. Leave the user's primary selection alone while typing.
        self.fields[index].question.select_region(0, 0);
    }
    fn reviewing(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("review")
    }

    fn review(self: &Rc<Self>) {
        if self.reviewing() {
            return self.show(self.index.get());
        }
        self.waiting.set(false);
        let rows = gtk::Box::new(Vertical, 3);
        let pane = gtk::ScrolledWindow::builder()
            .child(&rows)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(192)
            .propagate_natural_height(true)
            .build();
        for (i, field) in self.fields.iter().enumerate() {
            let row = gtk::Button::new();
            row.add_css_class("task-entry");
            let line = gtk::Box::new(Horizontal, 10);
            line.append(&ui::label(&format!("{:02}", i + 1), "section"));
            let values = gtk::Box::new(Vertical, 1);
            let question = ui::short(&field.question.text());
            question.set_single_line_mode(true);
            question.add_css_class("title");
            values.append(&question);
            let summary = ui::short(&field.edit.summary());
            summary.add_css_class(if field.edit.ready() {
                "minor"
            } else {
                "section"
            });
            values.append(&summary);
            line.append(&values);
            line.append(&ui::label("EDIT ›", "section"));
            row.set_child(Some(&line));
            let weak = Rc::downgrade(self);
            row.connect_clicked(move |_| {
                if let Some(form) = weak.upgrade() {
                    form.show(i);
                }
            });
            rows.append(&row);
        }
        self.stack.add_named(&pane, Some("review"));
        self.stack.set_visible_child(&pane);
        self.refresh();
        if let Some(first) = rows.first_child() {
            first.grab_focus();
        }
    }

    fn connect(self: &Rc<Self>, panel: &gtk::Box, review: &gtk::Button) {
        for (i, field) in self.fields.iter().enumerate() {
            let weak = Rc::downgrade(self);
            field.edit.on_edit(move || {
                if let Some(form) = weak.upgrade() {
                    let current = &form.fields[i];
                    if let Editor::Text(view) = &current.edit {
                        let text = ui::content(view);
                        for (button, value) in &current.options {
                            if &text == value {
                                button.add_css_class("picked");
                            } else {
                                button.remove_css_class("picked");
                            }
                        }
                    }
                    form.waiting.set(false);
                    // Clipboard reads can finish after the review opened.
                    // Never let an outdated excerpt stand in for the answer.
                    if form.reviewing() {
                        form.show(i);
                    } else {
                        form.refresh();
                    }
                }
            });
            let weak = Rc::downgrade(self);
            field.edit.activate(move || {
                if let Some(form) = weak.upgrade() {
                    if let Some(to) = enter_target(form.index.get(), &form.ready()) {
                        form.show(to);
                    } else if form.submit.is_sensitive() {
                        form.submit.emit_clicked()
                    }
                }
            });
        }
        let weak = Rc::downgrade(self);
        review.connect_clicked(move |_| {
            if let Some(form) = weak.upgrade() {
                form.review();
            }
        });
        let weak = Rc::downgrade(self);
        self.previous.connect_clicked(move |_| {
            if let Some(form) = weak.upgrade() {
                form.show(form.index.get().saturating_sub(1))
            }
        });
        let weak = Rc::downgrade(self);
        self.next.connect_clicked(move |_| {
            if let Some(form) = weak.upgrade() {
                form.show(form.index.get() + 1)
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, k, _, mods| {
            let Some(form) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if form.reviewing() && k == gdk::Key::Escape {
                form.show(form.index.get());
                return glib::Propagation::Stop;
            }
            if !mods.contains(gdk::ModifierType::ALT_MASK)
                || mods.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::SUPER_MASK,
                )
            {
                return glib::Propagation::Proceed;
            }
            let i = form.index.get();
            match k {
                gdk::Key::r if form.fields.len() > 1 => form.review(),
                _ if form.reviewing() => return glib::Propagation::Proceed,
                gdk::Key::Left if i > 0 => form.show(i - 1),
                gdk::Key::Right if i + 1 < form.fields.len() => form.show(i + 1),
                _ => {
                    let Some((b, _)) = k
                        .to_unicode()
                        .and_then(|v| v.to_digit(10))
                        .and_then(|n| n.checked_sub(1))
                        .and_then(|n| form.fields[i].options.get(n as usize))
                    else {
                        return glib::Propagation::Proceed;
                    };
                    b.emit_clicked();
                }
            }
            glib::Propagation::Stop
        });
        panel.add_controller(keys);
        self.refresh();
    }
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
    pub(crate) fn phone_question(&self) -> Option<Value> {
        let req = self.requests.front()?;
        let form = req.form.as_ref()?;
        let mut fields = Vec::new();
        for field in &form.fields {
            if matches!(field.edit, Editor::Secret(_)) {
                return None;
            }
            fields.push(json!({"text":field.question.text().as_str(),"options":field.options.iter().map(|(_,label)|label).collect::<Vec<_>>()}));
        }
        Some(json!({"ref":req.id.to_string(),"fields":fields}))
    }
    pub(crate) fn phone_answer(&self, request: &Value) -> Option<(Value, Value)> {
        let req = self.requests.front()?;
        if self.phone_question()?["ref"] != request["ref"] {
            return None;
        }
        let form = req.form.as_ref()?;
        let answers = request["answers"].as_array()?;
        if answers.len() != form.fields.len()
            || answers.iter().any(|a| {
                !a.is_string() || string(a).chars().count() > LIMIT || string(a).contains('\0')
            })
        {
            return None;
        }
        let result = response(
            form.fields
                .iter()
                .zip(answers)
                .map(|(f, a)| (f.id.clone(), string(a).to_owned())),
        )?;
        Some((req.id.clone(), result))
    }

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
    pub fn count(&self) -> usize {
        self.requests.len()
    }
    pub fn focus(&self) -> bool {
        self.requests.front().is_some_and(|r| {
            if let Some(form) = &r.form {
                form.focus()
            } else {
                r.panel.child_focus(gtk::DirectionType::TabForward)
            }
        })
    }
    pub fn elicit(&mut self, req: &Value, p: &Value) -> bool {
        if self.requests.iter().any(|r| r.id == *req) {
            return true;
        }
        if self.requests.len() >= 8 {
            return false;
        }
        let Some(panel) = crate::elicitation::panel(&self.tx, req, p) else {
            return false;
        };
        self.requests.push_back(Request {
            id: req.clone(),
            panel,
            fallback: crate::elicitation::cancel(),
            form: None,
        });
        self.show_next();
        true
    }
    pub fn ask(&mut self, req: &Value, p: &Value) -> bool {
        if self.requests.iter().any(|r| r.id == *req) {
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
        let stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .build();
        panel.append(&stack);
        let mut fields = Vec::new();
        for (i, q) in qs.iter().enumerate() {
            let page = gtk::Box::new(Vertical, 4);
            let body = gtk::Box::new(Vertical, 4);
            let scroll = gtk::ScrolledWindow::builder()
                .child(&body)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .max_content_height(111)
                .propagate_natural_height(true)
                .build();
            page.append(&scroll);
            stack.add_named(&page, Some(&i.to_string()));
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
            let edit = Editor::mount(
                &page,
                &question,
                q["isSecret"] == true,
                !items(&q["options"]).is_empty(),
            );
            let mut options = Vec::new();
            for option in items(&q["options"]) {
                let label = string(&option["label"]);
                if label.trim().is_empty() || label.contains('\0') || label.chars().count() > LIMIT
                {
                    continue;
                }
                let choose = gtk::Button::new();
                choose.add_css_class("answer-option");
                let line = gtk::Box::new(Horizontal, 8);
                if options.len() < 9 {
                    line.append(&ui::label(&format!("Alt {}", options.len() + 1), "minor"));
                }
                let name = wrap(label, "answer-name");
                name.set_hexpand(false);
                name.set_width_chars(-1);
                name.set_max_width_chars(31);
                line.append(&name);
                line.append(&wrap(string(&option["description"]), "minor"));
                choose.set_child(Some(&line));
                let value = label.to_owned();
                let input = edit.clone();
                choose.connect_clicked(move |_| {
                    input.choose(&value);
                    input.focus();
                });
                body.append(&choose);
                options.push((choose, label.to_owned()));
            }
            fields.push(Field {
                id: string(&q["id"]).to_owned(),
                question,
                edit,
                options,
            });
        }
        let buttons = gtk::Box::new(Horizontal, 6);
        let previous = icons::button("go-previous-symbolic");
        previous.set_tooltip_text(Some("Previous question  ·  Alt+Left"));
        previous.update_property(&[gtk::accessible::Property::Label("Previous question")]);
        let next = icons::button("go-next-symbolic");
        next.set_tooltip_text(Some("Next question  ·  Alt+Right"));
        next.update_property(&[gtk::accessible::Property::Label("Next question")]);
        if qs.len() > 1 {
            previous.add_css_class("attach-button");
            next.add_css_class("attach-button");
            buttons.append(&previous);
            buttons.append(&next);
        }
        let note = ui::short("Skip if untouched in 30s");
        note.add_css_class("minor");
        buttons.append(&note);
        let review = gtk::Button::new();
        let review_label = ui::label("REVIEW", "action");
        press::key(&review, &review_label, press::Style::Key);
        review.set_tooltip_text(Some("Review and edit answers  ·  Alt+R"));
        if qs.len() > 1 {
            buttons.append(&review);
        }
        let pass = action(
            if qs.len() > 1 { "SKIP ALL" } else { "SKIP" },
            press::Style::Key,
        );
        let tx = self.tx.clone();
        let id = req.clone();
        pass.connect_clicked(move |_| emit(&tx, Event::Answer(id.clone(), skip())));
        buttons.append(&pass);
        let submit = action(
            if qs.len() == 1 { "ANSWER" } else { "SEND ALL" },
            press::Style::Primary,
        );
        buttons.append(&submit);
        panel.append(&buttons);
        let form = Rc::new(Form {
            stack,
            fields,
            index: Cell::new(0),
            previous,
            next,
            review_label,
            submit,
            note,
            waiting: Cell::new(p["isBlocking"] == false),
        });
        form.connect(&panel, &review);
        // Some server builds wait on optional requests until a client replies.
        // Never invent an answer or discard a response the user has started.
        if p["isBlocking"] == false {
            let tx = self.tx.clone();
            let id = req.clone();
            let weak = Rc::downgrade(&form);
            let started = std::time::Instant::now();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
                use gtk::glib::ControlFlow;
                let Some(form) = weak.upgrade() else {
                    return ControlFlow::Break;
                };
                if !form.waiting.get() {
                    return ControlFlow::Break;
                }
                let left = 30u64.saturating_sub(started.elapsed().as_secs());
                if left == 0 {
                    emit(&tx, Event::Answer(id.clone(), skip()));
                    return ControlFlow::Break;
                }
                form.note.set_text(&format!("Skip if untouched in {left}s"));
                ControlFlow::Continue
            });
        }
        let tx = self.tx.clone();
        let id = req.clone();
        let weak = Rc::downgrade(&form);
        form.submit.connect_clicked(move |_| {
            let Some(form) = weak.upgrade() else { return };
            if let Some(result) =
                response(form.fields.iter().map(|f| (f.id.clone(), f.edit.value())))
            {
                emit(&tx, Event::Answer(id.clone(), result));
            }
        });
        self.requests.push_back(Request {
            id: req.clone(),
            panel,
            fallback: skip(),
            form: Some(form),
        });
        self.show_next();
        true
    }
    fn show_next(&self) {
        if let Some(req) = self.requests.front() {
            if self.pane.first_child().is_none() {
                self.pane.append(&req.panel);
            }
            self.pane.set_visible(true);
        } else {
            self.pane.set_visible(false);
        }
    }
    pub fn resolve(&mut self, id: &Value) -> bool {
        let Some(n) = self.requests.iter().position(|r| r.id == *id) else {
            return false;
        };
        let req = self.requests.remove(n).unwrap();
        if n == 0 {
            self.pane.remove(&req.panel);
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
            .map(|r| (r.id, r.fallback))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enter_advances_a_valid_answer_and_only_submits_a_complete_last_page() {
        assert_eq!(enter_target(0, &[false]), Some(0));
        assert_eq!(enter_target(0, &[true]), None);
        assert_eq!(enter_target(0, &[true, true]), Some(1));
        assert_eq!(enter_target(1, &[true, false]), Some(1));
        assert_eq!(enter_target(2, &[true, false, true]), Some(1));
        assert_eq!(enter_target(1, &[true, true]), None);
    }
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
    fn multiline_answers_stay_a_single_verbatim_value() {
        let text = "  Keep spacing.\n\n  Signed,\nŁukasz  ";
        let value = response([("details".into(), text.into())]).unwrap();
        assert_eq!(value["answers"]["details"]["answers"], json!([text]));
    }
    #[test]
    fn no_partial_or_duplicate_submission() {
        assert!(response([("a".into(), "  ".into())]).is_none());
        assert!(response([("a".into(), "one".into()), ("a".into(), "two".into())]).is_none());
    }
}
