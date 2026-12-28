//! Start a fresh thread with a confirmed plan. Keep the plan local until
//! the first Send so navigation, folder choice and access remain editable.
use crate::{Client, Event, Phase, Sender, emit, ui};
use gtk::prelude::*;

pub struct Attachment {
    pub bar: gtk::Box,
    title: gtk::Label,
}
impl Attachment {
    pub fn new(tx: &Sender) -> Self {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        bar.add_css_class("plan-draft");
        bar.set_visible(false);
        bar.append(&ui::label("PLAN", "section"));
        let title = ui::short("");
        bar.append(&title);
        let view = gtk::Button::with_label("View");
        view.set_tooltip_text(Some("View a copy of the proposed plan in Canvas"));
        let t = tx.clone();
        view.connect_clicked(move |_| emit(&t, Event::ShowPlan));
        bar.append(&view);
        let remove = crate::icons::button("window-close-symbolic");
        remove.set_tooltip_text(Some("Remove the plan from this draft"));
        let t = tx.clone();
        remove.connect_clicked(move |_| emit(&t, Event::RemovePlan));
        bar.append(&remove);
        Self { bar, title }
    }
}
pub fn prompt(server: &str, extra: &str) -> Option<String> {
    if server.trim().is_empty() || server.contains('\0') {
        return None;
    }
    if extra.trim().is_empty() {
        Some(server.into())
    } else {
        Some(format!("{server}\n\n{extra}"))
    }
}
impl Client {
    pub fn proposal(&mut self, text: Option<String>) {
        self.ui.proposal.bar.set_visible(text.is_some());
        let title = text
            .as_deref()
            .unwrap_or("")
            .trim_start()
            .trim_start_matches('#')
            .trim_start()
            .lines()
            .next()
            .unwrap_or("");
        self.ui.proposal.title.set_text(
            &title
                .chars()
                .take(180)
                .collect::<String>()
                .replace('\0', "�"),
        );
        self.active.proposal = text;
    }
    pub fn new_from_plan(&mut self, text: String) {
        if self.web.active || self.active.id.is_none() || text.trim().is_empty() {
            return;
        }
        if self.active.phase != Phase::Idle || !self.can_navigate() {
            self.ui.message(
                "Wait until this task finishes to start from its plan.",
                false,
            );
            return;
        }
        if self.drafts.new_chat_occupied(self.active.tx.page) {
            self.ui.message("New chat already has a draft or project. Send or clear it before starting from this plan.",true);
            return;
        }
        let folder = self.active.path.clone();
        self.navigate(None);
        if self.web.active || self.active.id.is_some() {
            return;
        }
        // Show the actual folder, even when it was auto-created for the
        // source thread. The user can choose another before sending.
        self.active.path = folder;
        self.active.automatic = self.active.path.is_empty();
        self.ui.project(&self.active.path);
        self.ui.plan.set_active(false);
        self.proposal(Some(text));
        self.ui.message(
            "Review access, add optional directions, then send to implement the plan.",
            false,
        );
        self.ui.prompt.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn implementation_uses_server_prompt_and_preserves_additions() {
        assert_eq!(
            super::prompt("Implement it.", "").as_deref(),
            Some("Implement it.")
        );
        assert_eq!(
            super::prompt("Prepared plan", "Keep the test.\n").as_deref(),
            Some("Prepared plan\n\nKeep the test.\n")
        );
        assert!(super::prompt("  ", "extra").is_none());
        assert!(super::prompt("a\0b", "").is_none());
    }
}
