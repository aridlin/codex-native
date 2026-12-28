use super::{Action, Agent, Detail, Pages, Step, clean};
use crate::{
    Client, Event, Sender, emit, icons,
    press::{self, Style},
    transcript::{items, string},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::Value;

pub(super) struct Dialog {
    window: gtk::Window,
    tx: Sender,
    generation: u64,
    rows: gtk::Box,
    scroll: gtk::ScrolledWindow,
    heading: gtk::Label,
    note: gtk::Label,
    back: gtk::Button,
    prev: gtk::Button,
    next: gtk::Button,
    refresh: gtk::Button,
}
impl Drop for Dialog {
    fn drop(&mut self) {
        self.window.close();
    }
}

fn action(tx: &Sender, g: u64, step: Step) {
    emit(tx, Event::Agents(Action::Do(g, step)))
}
fn key(text: &str, tx: &Sender, g: u64, step: Step) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(
        &b,
        &ui::label(text, "action"),
        if matches!(step, Step::Refresh) {
            Style::Primary
        } else {
            Style::Key
        },
    );
    let t = tx.clone();
    b.connect_clicked(move |_| action(&t, g, step));
    b
}
fn block(text: &str, class: &str) -> gtk::Label {
    let l = ui::label(text, class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_width_chars(1);
    l.set_hexpand(true);
    l
}
fn pad(row: &gtk::Box) {
    row.set_margin_top(9);
    row.set_margin_bottom(10);
    row.set_margin_start(13);
    row.set_margin_end(22);
}

// Show only user-facing text and tool captions. Never expose reasoning,
// hidden prompts, binary data, raw protocol objects or private tool output.
fn message(item: &Value) -> Option<(&'static str, String)> {
    let (kind, body) = match string(&item["type"]) {
        "userMessage" | "steeringUserMessage" => {
            let (prompt, _) = crate::attachments::history(&item["content"]);
            ("TASK", clean(&prompt, 8192))
        }
        "agentMessage"
            if item["moderation"]["moderated"] != true
                && !matches!(
                    string(&item["moderation"]["display"]["mode"]),
                    "block" | "hide"
                ) =>
        {
            ("AGENT", clean(string(&item["text"]), 24 * 1024))
        }
        "plan" => ("PLAN", clean(string(&item["text"]), 8192)),
        "commandExecution" | "webSearch" | "dynamicToolCall" | "mcpToolCall" | "fileChange" => {
            ("TOOL", crate::transcript::activity(item))
        }
        _ => return None,
    };
    (!body.is_empty()).then_some((kind, body))
}

impl Dialog {
    pub fn new(c: &Client, g: u64) -> Self {
        let tx = c.active.tx.clone();
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .title("Chat agents")
            .modal(true)
            .destroy_with_parent(true)
            .default_width(652)
            .default_height(440)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(34);
        let header = gtk::Box::new(H, 10);
        let heading = ui::short(&c.ui.title.text());
        heading.add_css_class("title");
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        header.append(&ui::label("AGENTS   /", "section"));
        header.append(&heading);
        header.append(&close);
        body.append(&header);
        let rows = gtk::Box::new(V, 8);
        rows.set_margin_end(6);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(128)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        body.append(&scroll);
        let bar = gtk::Box::new(H, 8);
        let note = ui::short("");
        note.add_css_class("section");
        let prev = key("PREV", &tx, g, Step::Previous);
        let next = key("NEXT", &tx, g, Step::Next);
        let refresh = key("REFRESH", &tx, g, Step::Refresh);
        refresh.set_tooltip_text(Some("Refresh this page  ·  F5"));
        let back = key("‹  AGENTS", &tx, g, Step::Back);
        back.set_visible(false);
        bar.append(&back);
        bar.append(&note);
        bar.append(&prev);
        bar.append(&next);
        bar.append(&refresh);
        body.append(&bar);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let w = window.downgrade();
        let t = tx.clone();
        keys.connect_key_pressed(move |_, k, _, _| {
            match k {
                gdk::Key::Escape => {
                    if let Some(w) = w.upgrade() {
                        w.close();
                    }
                }
                gdk::Key::F5 => action(&t, g, Step::Refresh),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        let t = tx.clone();
        window.connect_hide(move |_| action(&t, g, Step::Close));
        close.grab_focus();
        window.present();
        Self {
            window,
            tx,
            generation: g,
            rows,
            heading,
            scroll,
            note,
            back,
            prev,
            next,
            refresh,
        }
    }
    fn clear(&self) {
        while let Some(w) = self.rows.first_child() {
            self.rows.remove(&w);
        }
        self.scroll.vadjustment().set_value(0.);
    }
    pub fn loading(&self) {
        for w in [&self.prev, &self.next, &self.back, &self.refresh] {
            w.set_sensitive(false);
        }
        self.rows.set_sensitive(false);
        self.note.set_label("Loading…");
    }
    fn ready(&self, detail: bool, pages: &Pages) {
        self.rows.set_sensitive(true);
        self.refresh.set_sensitive(true);
        self.back.set_visible(detail);
        self.back.set_sensitive(detail);
        self.prev.set_sensitive(!pages.cursors.is_empty());
        self.next.set_sensitive(pages.next.is_some());
        self.prev.set_tooltip_text(Some(if detail {
            "Newer turns"
        } else {
            "Previous page"
        }));
        self.next
            .set_tooltip_text(Some(if detail { "Older turns" } else { "Next page" }));
        self.note
            .set_label(&format!("Read only   ·   Page {}", pages.cursors.len() + 1));
    }
    pub fn changed(&self) {
        self.note.set_label("New activity  ·  F5");
    }
    pub fn error(&self, detail: bool) {
        self.clear();
        self.ready(detail, &Pages::default());
        self.heading.set_label("Unavailable");
        self.rows.append(&block("Couldn’t load this page. Refresh to retry or check your server’s support for agent history.","error"));
    }
    pub fn list(&self, agents: &[Agent], pages: &Pages) {
        self.clear();
        self.ready(false, pages);
        self.heading.set_label("Delegated tasks");
        if agents.is_empty() {
            self.rows.append(&block(
                "No agents found on this page. Agents spawned directly by this chat appear here.",
                "minor",
            ));
        }
        for (index, a) in agents.iter().enumerate() {
            let body = gtk::Box::new(V, 5);
            pad(&body);
            let line = gtk::Box::new(H, 10);
            let name = ui::short(&a.name);
            name.add_css_class("title");
            line.append(&name);
            let model = ui::short(&a.model);
            model.add_css_class("minor");
            model.set_xalign(1.0);
            line.append(&model);
            line.append(&ui::label(a.status, "section"));
            body.append(&line);
            let caption = gtk::Box::new(H, 12);
            let task = block(&a.task, "minor");
            task.set_lines(2);
            task.set_ellipsize(gtk::pango::EllipsizeMode::End);
            caption.append(&task);
            caption.append(&ui::label("Messages  ›", "action"));
            body.append(&caption);
            let b = gtk::Button::new();
            press::key(&b, &body, Style::Field);
            let t = self.tx.clone();
            let g = self.generation;
            b.connect_clicked(move |_| action(&t, g, Step::Inspect(index)));
            self.rows.append(&b);
        }
    }
    pub fn history(&self, d: &Detail, turns: &[Value]) {
        self.clear();
        self.ready(true, &d.pages);
        self.heading.set_label(&d.agent.name);
        if turns.is_empty() {
            self.rows
                .append(&block("No saved messages on this page.", "minor"));
        }
        for turn in turns.iter().take(5) {
            let card = gtk::Box::new(V, 8);
            pad(&card);
            let status = match string(&turn["status"]) {
                "completed" => "Completed",
                "inProgress" => "In progress",
                "interrupted" => "Interrupted",
                "failed" => "Failed",
                _ => "Turn",
            };
            let header = gtk::Box::new(H, 8);
            let title = ui::short(status);
            title.add_css_class("section");
            header.append(&title);
            if let Some(when) = turn["startedAt"]
                .as_i64()
                .and_then(|v| glib::DateTime::from_unix_local(v).ok())
                .and_then(|v| v.format("%d %b    %H:%M").ok())
            {
                header.append(&ui::label(&when, "minor"));
            }
            card.append(&header);
            let mut shown = 0;
            let mut size = 0;
            let it = items(&turn["items"]);
            for (index, v) in it.iter().enumerate() {
                if index >= 512 || shown >= 80 || size >= 100 * 1024 {
                    card.append(&ui::label("Long turn truncated", "minor"));
                    break;
                }
                let Some((kind, body)) = message(v) else {
                    continue;
                };
                let row = gtk::Box::new(H, 8);
                let label = ui::label(kind, "section");
                label.set_width_chars(6);
                label.set_valign(gtk::Align::Start);
                row.append(&label);
                let text = block(&body, if kind == "TOOL" { "minor" } else { "" });
                text.set_selectable(true);
                row.append(&text);
                if kind == "AGENT" {
                    let copy = gtk::Button::with_label("Copy");
                    copy.add_css_class("code-action");
                    copy.set_valign(gtk::Align::Start);
                    let value = body.clone();
                    copy.connect_clicked(move |b| {
                        b.clipboard().set_text(&value);
                        b.set_label("Copied");
                    });
                    row.append(&copy);
                }
                card.append(&row);
                shown += 1;
                size += body.len();
            }
            if shown == 0 {
                card.append(&ui::label("No displayable messages yet.", "minor"));
            }
            self.rows.append(&press::plate(&card, &card, Style::Field));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_displayable_messages() {
        assert_eq!(
            message(&json!({"type":"agentMessage","text":"done"})),
            Some(("AGENT", "done".into()))
        );
        for item in [
            json!({"type":"reasoning","text":"hidden"}),
            json!({"type":"agentMessage","text":"hidden","moderation":{"display":{"mode":"hide"}}}),
            json!({"type":"functionCallOutput","output":"internal"}),
        ] {
            assert_eq!(message(&item), None);
        }
    }
}
