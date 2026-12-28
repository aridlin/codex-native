//! A view of Recent, separate from the server's section and title query.
//! Keep row indices stable when a completion or an edit changes membership.
use crate::{
    Client, Event, Phase, Sender, chat,
    drafts::Drafts,
    emit, icons,
    inbox::{self, Filter},
    transcript::string,
    ui,
};
use gtk::prelude::*;
use serde_json::Value;

impl Filter {
    fn title(self) -> &'static str {
        match self {
            Self::All => "All chats",
            Self::Unread => "Unread",
            Self::Pinned => "Pinned",
            Self::NeedsYou => "Needs you",
            Self::Running => "Running",
            Self::Drafts => "Drafts",
            Self::Codex => "Codex",
            Self::ChatGpt => "ChatGPT",
        }
    }
}

pub struct RecentFilter {
    pub button: gtk::MenuButton,
    pub bar: gtk::Box,
    arrow: gtk::DrawingArea,
    label: gtk::Label,
    choices: Vec<(Filter, gtk::Button)>,
}

impl RecentFilter {
    pub fn new(caption: &gtk::Label, tx: &Sender) -> Self {
        use gtk::Orientation::{Horizontal as H, Vertical as V};
        let button = gtk::MenuButton::new();
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.add_css_class("recent-filter");
        let css = gtk::CssProvider::new();
        css.load_from_string(
            "
            .recent-filter > button {padding: 2px 3px 2px 0; min-height:20px; color:#86ee76;}
            .recent-filter ~ button.image-button {padding:5px 8px; min-width:16px;}
            .recent-filters {margin:8px; min-width:162px;}
            .recent-filters button {padding:2px 9px; border-left:3px solid transparent;}
            .recent-filters button label {font-size:13px;}
            .recent-filters button.chosen {background:#155835; border-color:#86ee76;}
            .recent-filters button.chosen label {font-weight:bold; color:#86ee76;}
        ",
        );
        gtk::style_context_add_provider_for_display(
            &button.display(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let head = gtk::Box::new(H, 3);
        caption.set_hexpand(false);
        head.append(caption);
        let arrow = icons::icon("go-down-symbolic");
        head.append(&arrow);
        head.set_halign(gtk::Align::Start);
        button.set_child(Some(&head));
        button.update_property(&[gtk::accessible::Property::Label("Filter recent chats")]);
        let menu = gtk::Popover::new();
        menu.set_halign(gtk::Align::Start);
        let body = gtk::Box::new(V, 2);
        body.add_css_class("recent-filters");
        body.append(&ui::label("FILTER RECENT", "section"));
        let mut choices = Vec::new();
        for filter in [
            Filter::All,
            Filter::Unread,
            Filter::Pinned,
            Filter::NeedsYou,
            Filter::Running,
            Filter::Drafts,
            Filter::Codex,
            Filter::ChatGpt,
        ] {
            if filter == Filter::Codex {
                body.append(&gtk::Separator::new(H));
            }
            let choice = gtk::Button::new();
            let content = gtk::Box::new(H, 6);
            if matches!(filter, Filter::Codex | Filter::ChatGpt) {
                content.append(&ui::product_icon(filter == Filter::ChatGpt));
            }
            content.append(&ui::label(filter.title(), ""));
            choice.set_child(Some(&content));
            let (pop, tx) = (menu.downgrade(), tx.clone());
            choice.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                emit(&tx, Event::Filter(filter));
            });
            body.append(&choice);
            choices.push((filter, choice));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&body)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(304)
            .build();
        menu.set_child(Some(&scroll));
        button.set_popover(Some(&menu));

        let bar = gtk::Box::new(H, 2);
        bar.add_css_class("section-bar");
        bar.set_visible(false);
        let change = gtk::Button::new();
        let label = ui::short("");
        change.set_child(Some(&label));
        change.set_hexpand(true);
        change.set_tooltip_text(Some("Change filter"));
        let trigger = button.downgrade();
        change.connect_clicked(move |_| {
            if let Some(button) = trigger.upgrade() {
                button.popup();
            }
        });
        bar.append(&change);
        let clear = icons::button("window-close-symbolic");
        clear.set_tooltip_text(Some("Clear chat filter"));
        let tx = tx.clone();
        clear.connect_clicked(move |_| emit(&tx, Event::Filter(Filter::All)));
        bar.append(&clear);
        Self {
            button,
            bar,
            arrow,
            label,
            choices,
        }
    }

    pub(super) fn configure(&self, inbox: &inbox::Inbox) {
        self.arrow.set_visible(!inbox.archived);
        self.button.set_sensitive(!inbox.archived);
        self.button
            .set_tooltip_text((!inbox.archived).then_some("Filter recent chats"));
        self.bar.set_visible(inbox.filter != Filter::All);
        for (f, choice) in &self.choices {
            choice.set_visible(
                !matches!(f, Filter::Codex | Filter::ChatGpt) || inbox.scope.is_none(),
            );
            if *f == inbox.filter {
                choice.add_css_class("chosen");
            } else {
                choice.remove_css_class("chosen");
            }
        }
    }
}

impl Client {
    pub fn filter_recent(&mut self, filter: Filter) {
        if self.inbox.archived
            || self.inbox.filter == filter
            || (self.inbox.scope.is_some() && filter == Filter::ChatGpt)
        {
            return;
        }
        self.inbox.filter = filter;
        self.render_list();
        if let Some(scroll) = self.ui.list.adjustment() {
            scroll.set_value(scroll.lower());
        }
    }

    pub(super) fn recent_match(&self, row: &Value) -> bool {
        let filter = self.inbox.filter;
        let web = inbox::web(row);
        let id = string(&row["id"]);
        match filter {
            Filter::All => true,
            Filter::Pinned => row["pinned"] == true,
            Filter::Unread => self.active.receipts.unread(web, id),
            Filter::Codex => !web,
            Filter::ChatGpt => web,
            Filter::Drafts if self.drafts.has(web, Some(id)) => true,
            Filter::Drafts
                if web == self.web.active
                    && (if web { &self.web.id } else { &self.active.id }).as_deref()
                        == Some(id) =>
            {
                Drafts::live(self)
            }
            _ if web => {
                filter == Filter::Running
                    && self.web.active
                    && self.web.id.as_deref() == Some(id)
                    && (self.web.busy || self.web.pending == Some(chat::Action::Send))
            }
            _ => {
                let current = (!self.web.active).then_some((&self.active, &self.ui.page));
                current
                    .into_iter()
                    .chain(self.other_pages())
                    .any(|(task, page)| {
                        if task.id.as_deref() != Some(id) {
                            return false;
                        }
                        match filter {
                            Filter::Running => {
                                matches!(
                                    task.phase,
                                    Phase::Starting | Phase::Running | Phase::Stopping
                                ) || task.goal.running()
                            }
                            Filter::NeedsYou => {
                                let (approvals, deferred) = task.reviews.counts();
                                page.questions.count() > 0
                                    || approvals > 0
                                    || deferred > 0
                                    || task.interrupted
                                    || (task.flow.queued(id) && !task.flow.armed(id))
                            }
                            Filter::Drafts => {
                                page.prompt.buffer().char_count() != 0
                                    || !page.attachments.is_empty()
                                    || task.proposal.is_some()
                            }
                            _ => false,
                        }
                    })
            }
        }
    }

    pub fn refresh_recent(&self) {
        let filter = self.inbox.filter;
        if filter == Filter::All {
            return;
        }
        let mut count = 0;
        for (chat, badge) in self.chats.iter().zip(&self.tasks.badges) {
            let Some(row) = badge.ancestor(gtk::ListBoxRow::static_type()) else {
                continue;
            };
            let visible = self.recent_match(chat);
            if row.property::<bool>("visible") != visible {
                row.set_visible(visible);
            }
            count += usize::from(visible);
        }
        let label = &self.ui.recent_filter.label;
        let text = format!("{}  ·  {count}", filter.title());
        if label.text() != text {
            label.set_text(&text);
        }
    }
}
