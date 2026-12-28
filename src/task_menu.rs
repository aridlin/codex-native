//! Compact task switcher for narrow screens with a collapsed sidebar.
use crate::{Event, Sender, drafts::Count, emit, ui};
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub state: &'static str,
    pub unread: bool,
}

fn draft_warning(d: Count) -> (String, String) {
    let count = d.total();
    let name = if count == 1 { "draft" } else { "drafts" };
    let sources = match (d.codex, d.chatgpt) {
        (0, _) => "ChatGPT".to_owned(),
        (_, 0) => "Codex".to_owned(),
        (a, b) => format!("{a} Codex and {b} ChatGPT"),
    };
    let location = match (d.current, count) {
        (true, 1) => "In this chat",
        (false, _) => "In other chats",
        _ => "In this chat and others",
    };
    let loss = if d.failed {
        "Autosave could not save everything. Review your drafts before quitting."
    } else if count == 1 {
        "Quitting will discard this draft and any attachments."
    } else {
        "Quitting will discard these drafts and any attachments."
    };
    (
        format!("Quit with {count} unsent {name}?"),
        format!("{location} · {sources}\n{loss}"),
    )
}

pub struct Switcher {
    pub button: gtk::MenuButton,
    rows: gtk::Box,
    items: RefCell<Vec<Item>>,
    tx: Sender,
    protected: Rc<Cell<(usize, Count)>>,
}
impl Switcher {
    pub fn new(tx: &Sender) -> Self {
        let button = gtk::MenuButton::new();
        button.add_css_class("task-menu");
        button.set_tooltip_text(Some("Other chats in this window  ·  Ctrl+Tab"));
        button.set_visible(false);
        let pop = gtk::Popover::new();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 7);
        body.add_css_class("compact-fields");
        body.append(&ui::label("OTHER CHATS    /    CTRL TAB", "section"));
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 3);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&rows)
            .min_content_width(280)
            .propagate_natural_height(true)
            .max_content_height(260)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        body.append(&scroller);
        let all = gtk::Button::with_label("All tasks   ·   Ctrl Shift K");
        let (menu, events) = (button.downgrade(), tx.clone());
        all.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            emit(&events, Event::Board(crate::board::Action::Open));
        });
        body.append(&all);
        pop.set_child(Some(&body));
        button.set_popover(Some(&pop));
        // Closing the window also closes the only server transport. Protect
        // unseen work, including any queued follow-ups, from accidental exit.
        let protected = Rc::new(Cell::new((0usize, Count::default())));
        Self {
            button,
            rows,
            items: RefCell::default(),
            tx: tx.clone(),
            protected,
        }
    }

    pub fn guard(&self, window: &gtk::ApplicationWindow, prepare: impl Fn() -> bool + 'static) {
        let reviews = self.tx.clone();
        let active = self.protected.clone();
        let pending = Rc::new(Cell::new(false));
        let approved = Rc::new(Cell::new(false));
        window.connect_close_request(move |win| {
            if !prepare() { return glib::Propagation::Stop; }
            let (work,drafts)=active.get();
            if approved.replace(false) || (work == 0 && (drafts.total() == 0 || drafts.recovery)) {
                return glib::Propagation::Proceed;
            }
            if pending.replace(true) {
                return glib::Propagation::Stop;
            }
            let (title, detail) = if work > 0 {
                ("Quit with unfinished work?".into(), "Quitting ends local tasks. Queued messages, attachments and unsaved drafts will be lost.".into())
            } else {
                draft_warning(drafts)
            };
            let mut buttons = vec!["Keep working"];
            if work == 0 { buttons.push("Review drafts"); }
            let quit = buttons.len() as i32;
            buttons.push("Quit");
            let query = gtk::AlertDialog::builder()
                .message(title)
                .detail(detail)
                .buttons(buttons)
                .cancel_button(0)
                .default_button(0)
                .build();
            let pending = pending.clone();
            let approved = approved.clone();
            let target = win.downgrade();
            let events = reviews.clone();
            let active_guard = active.clone();
            query.choose(Some(win), gtk::gio::Cancellable::NONE, move |result| {
                pending.set(false);
                if let Ok(index) = result && let Some(w) = target.upgrade() {
                    if index == quit {
                        // A task may have started while the dialog was open.
                        approved.set(active_guard.get() == (work, drafts));
                        w.close();
                    } else if index == 1 {
                        emit(&events, Event::Drafts);
                    }
                }
            });
            glib::Propagation::Stop
        });
    }
    pub fn sync(&self, items: Vec<Item>, running: usize, drafts: Count) {
        self.protected.set((running, drafts));
        if *self.items.borrow() == items {
            return;
        }
        let count = items.len();
        self.button.set_visible(count != 0);
        let pending = items.iter().any(|i| matches!(i.state, "ANSWER" | "REVIEW"));
        if pending || items.iter().any(|i| i.unread) {
            self.button.add_css_class("attention");
        } else {
            self.button.remove_css_class("attention");
        }
        let caption = match (count, pending) {
            (_, true) => format!("! {count}"),
            (1, _) => "1 CHAT".into(),
            _ => format!("{count} CHATS"),
        };
        self.button.set_label(&caption);
        while let Some(w) = self.rows.first_child() {
            self.rows.remove(&w);
        }
        for item in &items {
            let b = gtk::Button::new();
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let name = ui::short(&item.name);
            name.set_max_width_chars(28);
            line.append(&name);
            line.append(&ui::label(item.state, "section"));
            b.set_child(Some(&line));
            if item.unread {
                b.add_css_class("unread-task");
            }
            b.set_tooltip_text(Some(&item.name));
            let (id, tx, menu) = (item.id.clone(), self.tx.clone(), self.button.downgrade());
            b.connect_clicked(move |_| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                emit(&tx, Event::Reveal(false, id.clone()));
            });
            self.rows.append(&b);
        }
        self.items.replace(items);
    }
}
