//! A window-local index of unsent drafts. Preview only a short text excerpt.
//! Selection moves the original editor snapshot via ordinary navigation.
use super::{Action, Key};
use crate::{
    Client, Conversation, Event, chat, emit, icons,
    press::{self, Style},
    tabs, ui,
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
        let mut push = |c: &Conversation, p: &ui::Page, web: &chat::Web, here: bool| {
            let text = p.prompt.buffer();
            if !super::Drafts::editor(c, p) {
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
                    key: Key::visible(c, web),
                    name: p.title.text().into(),
                    cwd: c.path.clone(),
                },
                here,
                preview: if let Some(original) = p.recall.original_draft() {
                    sample(&original, c.proposal.is_some())
                } else if head.trim().is_empty() && text.char_count() > 180 {
                    sample(&ui::content(&p.prompt), c.proposal.is_some())
                } else {
                    sample(&head, c.proposal.is_some())
                },
                attachments: !p.attachments.is_empty() || c.proposal.is_some(),
            });
        };
        push(&self.active, &self.ui.page, &self.web, true);
        for (c, p, web) in self.other_draft_pages() {
            push(c, p, web, false)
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
                row.target.key.id.is_some(),
                row.target.key.web,
                row.target.name.to_lowercase(),
            )
        });
        rows
    }
    pub fn open_draft(&mut self, t: Target) {
        if !self.foreground || self.login != t.login || !self.can_navigate() {
            return;
        }
        if t.key == Key::current(self) {
            self.ui.dismiss_drawer();
            self.ui.prompt.grab_focus();
            return;
        }
        let other = self
            .other_draft_pages()
            .find_map(|(c, _, web)| (Key::visible(c, web) == t.key).then_some(c.tx.page));
        if other.is_none()
            && !self
                .drafts
                .0
                .borrow()
                .get(&t.key)
                .is_some_and(super::Saved::content)
        {
            self.ui.message("This draft is no longer available.", false);
            return;
        }
        self.ui.preview.widget().set_visible(false);
        if let Some(id) = &t.key.id {
            self.navigate(Some(json!({"product":if t.key.web{"chatgpt"}else{"codex"},"id":id,"name":t.name,"cwd":t.cwd})));
        } else if let Some(page) = other {
            // Blank tabs have no history row. A live one owns its editor.
            self.tab_action(tabs::Action::Select(page));
        } else if t.key.page == Some(self.active.tx.page)
            && self.active.id.is_none()
            && self.web.id.is_none()
        {
            self.ui.switch.set_active(t.key.web);
        } else {
            // A parked blank can outlive its original tab. Open the selected
            // snapshot in a fresh tab without replacing another unsent draft.
            let previous = self.active.tx.page;
            self.tab_action(tabs::Action::New);
            if self.active.tx.page == previous {
                return;
            }
            self.web.clear();
            self.set_product(t.key.web);
            if let Some(page) = t.key.page
                && self.consume_closed_blank(page)
            {
                self.drafts.move_blank_pair(page, self.active.tx.page);
                self.drafts.clone().restore(self);
            } else {
                self.drafts.clone().restore_from(self, t.key);
            }
            self.sync();
            self.refresh_badges();
        }
    }
    pub fn show_drafts(&mut self) {
        if !self.foreground || !self.can_navigate() {
            self.ui
                .message("Finish loading the current chat to switch drafts.", false);
            return;
        }
        if !self.recovery.enabled() {
            self.load_recovery();
        }
        self.flush_recovery();
        let rows = self.draft_rows();
        let w = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Unsent drafts")
            .default_width(612)
            .default_height(444)
            .build();
        // Account changes close all window-local chat management surfaces.
        w.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(32);
        let head = gtk::Box::new(H, 8);
        let title = ui::label(
            &format!(
                "UNSENT DRAFTS   /   {}",
                rows.len() + self.recovery.rows().len()
            ),
            "section",
        );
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
        self.recovered_list(&w, &list);
        if !self.recovery.rows().is_empty() {
            list.append(&ui::label("THIS WINDOW", "section"));
        }
        if rows.is_empty() {
            list.append(&ui::label("No unsent drafts in this window.", "minor"));
        }
        for r in rows {
            let b = gtk::Button::new();
            b.add_css_class("catalog-tool");
            let col = gtk::Box::new(V, 4);
            let line = gtk::Box::new(H, 8);
            line.append(&ui::product_icon(r.target.key.web));
            let name = ui::short(if r.target.key.id.is_some() {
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
                if r.target.key.web { "CHATGPT" } else { "CODEX" },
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
        self.recovery_footer(&w, &body);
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

impl Client {
    fn recovery_button(&self, parent: &gtk::Window, name: &str, action: Action) -> gtk::Button {
        let button = gtk::Button::new();
        let style = if matches!(action, Action::Disable | Action::Delete(_)) {
            Style::Danger
        } else {
            Style::Key
        };
        press::key(&button, &ui::label(name, "action"), style);
        let win = parent.downgrade();
        let tx = self.active.tx.clone();
        let login = self.login;
        button.connect_clicked(move |_| {
            let Some(w)=win.upgrade() else{return};
            let tx=tx.clone();
            let window=win.clone();
            let finish=move || {
                if let Some(window)=window.upgrade() && window.is_visible() {
                    window.close();
                    emit(&tx,Event::Recover(login,action));
                }
            };
            let (title,details,yes)=match action {
                Action::Enable=>("Save drafts on this device?",
                "Codex and ChatGPT drafts, including sensitive text and supported attachments, are saved in a private local file for this profile. Turn off autosave to delete those copies.","Enable recovery"),
                Action::Disable=>("Turn off autosave and erase saved drafts?",
                "Saved drafts for this profile will be deleted from this device. Open drafts stay in memory.","Turn off and erase"),
                Action::Delete(_)=>("Delete this recovered draft?",
                "This removes the saved draft from this device.","Delete"),
                Action::Restore(_)=>return finish(),
            };
            gtk::AlertDialog::builder().message(title).detail(details).buttons(["Cancel",yes])
                .default_button(0).cancel_button(0).build()
                .choose(Some(&w),gtk::gio::Cancellable::NONE, move |r| if matches!(r,Ok(1)){finish()});
        });
        button
    }
    fn recovery_footer(&self, w: &gtk::Window, body: &gtk::Box) {
        let footer = gtk::Box::new(H, 8);
        let info = gtk::Box::new(V, 3);
        info.set_hexpand(true);
        let enabled = self.recovery.enabled();
        info.append(&ui::label(
            if enabled {
                "AUTOSAVE   /   ON"
            } else {
                "AUTOSAVE   /   OFF"
            },
            "section",
        ));
        let issue = self.recovery.issue.or_else(|| {
            (!self.recovery.available()).then_some("Waiting for an account or local profile.")
        });
        let note = ui::label(
            issue.unwrap_or(if enabled {
                "Codex and ChatGPT · private local file"
            } else {
                "Drafts clear when you quit this window."
            }),
            "minor",
        );
        note.set_wrap(true);
        note.set_max_width_chars(44);
        note.set_halign(gtk::Align::Start);
        if issue.is_some() {
            note.add_css_class("error");
        }
        info.append(&note);
        footer.append(&info);
        if self.recovery.available() {
            let b = if enabled {
                self.recovery_button(w, "Turn off", Action::Disable)
            } else {
                self.recovery_button(w, "Enable…", Action::Enable)
            };
            b.set_valign(gtk::Align::Center);
            footer.append(&b);
        }
        body.append(&footer);
    }
    fn recovered_list(&self, w: &gtk::Window, list: &gtk::Box) {
        let rows = self.recovery.rows();
        if rows.is_empty() {
            return;
        }
        list.append(&ui::label(
            &format!("FROM EARLIER SESSIONS   /   {}", rows.len()),
            "section",
        ));
        for (i, row) in rows.iter().enumerate() {
            let text = &row.text;
            let card = gtk::Box::new(V, 4);
            card.add_css_class("compact-fields");
            let header = gtk::Box::new(H, 6);
            header.append(&ui::product_icon(row.web));
            header.append(&ui::label(
                if row.web { "CHATGPT" } else { "CODEX" },
                "section",
            ));
            if !row.files.is_null() || row.proposal.is_some() {
                header.append(&icons::icon("mail-attachment-symbolic"));
            }
            let preview = ui::short(&sample(text, row.proposal.is_some()));
            preview.add_css_class("title");
            header.append(&preview);
            let expand = gtk::ToggleButton::with_label("View");
            let copy = gtk::Button::with_label("Copy");
            let content = ui::label("", "");
            content.set_selectable(true);
            content.set_valign(gtk::Align::Start);
            content.set_wrap(true);
            content.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            content.set_width_chars(1);
            let full = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&content)
                .min_content_height(100)
                .visible(false)
                .build();
            let data = std::rc::Rc::new(text.clone());
            let details = data.clone();
            let view = full.downgrade();
            expand.connect_toggled(move |b| {
                if let Some(view) = view.upgrade() {
                    content.set_text(if b.is_active() { details.as_str() } else { "" });
                    view.set_visible(b.is_active());
                    b.set_label(if b.is_active() { "Hide" } else { "View" });
                }
            });
            copy.connect_clicked(move |b| {
                b.clipboard().set_text(&data);
                b.set_label("Copied");
            });
            let actions = gtk::Box::new(H, 4);
            actions.append(&expand);
            actions.append(&copy);
            let count = ui::short(&format!("{} chars", text.chars().count()));
            count.add_css_class("minor");
            actions.append(&count);
            let restore = self.recovery_button(w, "Restore", Action::Restore(i));
            restore.set_tooltip_text(Some("Restore here or in a new tab if this composer is occupied or belongs to the other mode"));
            actions.append(&restore);
            actions.append(&self.recovery_button(w, "Delete", Action::Delete(i)));
            card.append(&header);
            card.append(&actions);
            card.append(&full);
            list.append(&card);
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
