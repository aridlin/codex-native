//! A window-local index of unsent drafts. Preview only a short text excerpt.
//! Selection moves the original editor snapshot via ordinary navigation.
use super::Key;
use crate::{
    Client, Conversation, Event, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::json;

#[derive(Clone)]
pub struct Target {
    login: u64,
    key: Key,
    name: String,
    cwd: String,
}
struct Row {
    target: Target,
    preview: String,
    here: bool,
    attachments: bool,
}

fn sample(text: &str, plan: bool) -> String {
    let s = text
        .trim_start()
        .chars()
        .take(180)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !s.is_empty() {
        s
    } else if plan {
        "Attached plan".into()
    } else {
        "Attachment only".into()
    }
}

impl Client {
    fn draft_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut push = |c: &Conversation, p: &ui::Page, here: bool| {
            let text = p.prompt.buffer();
            if text.char_count() == 0 && p.attachments.is_empty() && c.proposal.is_none() {
                return;
            }
            let start = text.start_iter();
            let head = text.text(
                &start,
                &text.iter_at_offset(text.char_count().min(180)),
                false,
            );
            rows.push(Row {
                target: Target {
                    login: self.login,
                    key: if here {
                        Key::current(self)
                    } else {
                        Key(false, c.id.clone())
                    },
                    name: p.title.text().into(),
                    cwd: c.path.clone(),
                },
                here,
                preview: sample(&head, c.proposal.is_some()),
                attachments: !p.attachments.is_empty() || c.proposal.is_some(),
            });
        };
        push(&self.active, &self.ui.page, true);
        for (c, p) in self.other_pages() {
            push(c, p, false)
        }
        let saved = self.drafts.0.borrow();
        for (key, s) in saved.iter().filter(|(_, s)| s.content()) {
            rows.push(Row {
                target: Target {
                    login: self.login,
                    key: key.clone(),
                    name: s.name.clone(),
                    cwd: s.cwd.clone(),
                },
                here: false,
                preview: sample(&s.text, s.proposal.is_some()),
                attachments: !s.files.is_empty() || s.proposal.is_some(),
            })
        }
        rows.sort_by_cached_key(|row| {
            (
                !row.here,
                row.target.key.1.is_some(),
                row.target.key.0,
                row.target.name.to_lowercase(),
            )
        });
        rows
    }
    pub fn open_draft(&mut self, t: Target) {
        if !self.foreground || self.login != t.login || !self.can_navigate() {
            return;
        }
        let Key(web, id) = &t.key;
        if t.key == Key::current(self) {
            self.ui.dismiss_drawer();
            self.ui.prompt.grab_focus();
            return;
        }
        let open_page = !web && id.as_ref().is_some_and(|id| self.has_background_task(id));
        if !open_page && !self.drafts.has(*web, id.as_deref()) {
            self.ui.message("This draft is no longer available.", false);
            return;
        }
        self.ui.preview.widget().set_visible(false);
        if let Some(id) = id {
            self.navigate(Some(json!({"product":if *web{"chatgpt"}else{"codex"},"id":id,"name":t.name,"cwd":t.cwd})));
        } else {
            self.navigate(None);
            if *web && self.active.id.is_none() && self.web.id.is_none() && !self.web.active {
                self.ui.switch.set_active(true);
            }
        }
    }
    pub fn show_drafts(&self) {
        if !self.foreground || !self.can_navigate() {
            self.ui
                .message("Finish loading the current chat to switch drafts.", false);
            return;
        }
        let rows = self.draft_rows();
        let w = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Unsent drafts")
            .default_width(564)
            .default_height(376)
            .build();
        // Account changes close all window-local chat management surfaces.
        w.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(32);
        let head = gtk::Box::new(H, 8);
        let title = ui::label(&format!("UNSENT DRAFTS   /   {}", rows.len()), "section");
        title.set_hexpand(true);
        head.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let weak = w.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);
        let list = gtk::Box::new(V, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .margin_top(11)
            .margin_bottom(18)
            .margin_start(12)
            .margin_end(20)
            .build();
        if rows.is_empty() {
            list.append(&ui::label("No unsent drafts in this window.", "minor"));
        }
        for r in rows {
            let b = gtk::Button::new();
            b.add_css_class("catalog-tool");
            let col = gtk::Box::new(V, 4);
            let line = gtk::Box::new(H, 8);
            line.append(&ui::product_icon(r.target.key.0));
            let name = ui::short(if r.target.key.1.is_some() {
                &r.target.name
            } else {
                "New chat"
            });
            name.add_css_class("title");
            line.append(&name);
            if r.attachments {
                line.append(&icons::icon("mail-attachment-symbolic"));
            }
            if r.here {
                line.append(&ui::label("CURRENT", "minor"));
            }
            line.append(&ui::label(
                if r.target.key.0 { "CHATGPT" } else { "CODEX" },
                "section",
            ));
            col.append(&line);
            let preview = ui::short(&r.preview);
            preview.add_css_class("minor");
            col.append(&preview);
            b.set_child(Some(&col));
            let weak = w.downgrade();
            let tx = self.active.tx.clone();
            b.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.close();
                    emit(&tx, Event::RestoreDraft(r.target.clone()));
                }
            });
            list.append(&b);
        }
        let panel = press::plate(&scroll, &list, Style::Panel);
        panel.set_vexpand(true);
        body.append(&panel);
        let note = ui::label(
            "Choose a draft to edit it. Drafts clear when you quit the app.",
            "minor",
        );
        note.add_css_class("catalog-note");
        body.append(&note);
        w.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let weak = w.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        w.add_controller(keys);
        w.present();
        if let Some(first) = list.first_child() {
            first.grab_focus();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sample;
    #[test]
    fn excerpts_are_bounded_and_do_not_contain_attachment_payloads() {
        assert_eq!(sample("   text\nfrom  draft ", false), "text from draft");
        assert_eq!(sample("", true), "Attached plan");
        assert_eq!(sample("", false), "Attachment only");
        assert_eq!(sample(&"中".repeat(300), false).chars().count(), 180);
    }
}
