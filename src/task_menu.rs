//! Compact task switcher for narrow screens with a collapsed sidebar.
use crate::{Event, Sender, emit, ui};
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

pub struct Switcher {
    pub button: gtk::MenuButton,
    rows: gtk::Box,
    items: RefCell<Vec<Item>>,
    tx: Sender,
    protected: Rc<Cell<(usize, usize)>>,
}
impl Switcher {
    pub fn new(window: &gtk::ApplicationWindow, tx: &Sender) -> Self {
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
        let protected = Rc::new(Cell::new((0usize, 0usize)));
        let active = protected.clone();
        let pending = Rc::new(Cell::new(false));
        let approved = Rc::new(Cell::new(false));
        window.connect_close_request(move |win| {
            let (work,drafts)=active.get();
            if approved.replace(false) || (work==0 && drafts==0) {
                return glib::Propagation::Proceed;
            }
            if pending.replace(true) {
                return glib::Propagation::Stop;
            }
            let query = gtk::AlertDialog::builder()
                .message(if work>0 {"Quit with unfinished work?"}else{"Quit with unsent drafts?"})
                .detail(if work>0 {"Quitting ends local tasks. Queued messages, attachments and unsaved drafts will be lost."}else{"Only Codex text with recovery enabled can be restored. Choose Keep working and press Ctrl+Shift+D to review drafts."})
                .buttons(["Keep working", "Quit"])
                .cancel_button(0)
                .default_button(0)
                .build();
            let pending = pending.clone();
            let approved = approved.clone();
            let target = win.downgrade();
            query.choose(Some(win), gtk::gio::Cancellable::NONE, move |result| {
                pending.set(false);
                if matches!(result, Ok(1)) && let Some(w) = target.upgrade() {
                    approved.set(true);
                    w.close();
                }
            });
            glib::Propagation::Stop
        });
        Self {
            button,
            rows,
            items: RefCell::default(),
            tx: tx.clone(),
            protected,
        }
    }
    pub fn sync(&self, items: Vec<Item>, running: usize, drafts: usize) {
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
