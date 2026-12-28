//! Bounded, window-local history. The log retains neither notification bodies
//! nor chat names. A dialog resolves names from already loaded metadata only.
use super::Alert;
use crate::{
    Client, Event, Sender, emit, icons, inbox,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::{Rc, Weak},
};

const LIMIT: usize = 100;
const FILTERS: [&str; 4] = ["All", "Questions", "Permissions", "Results"];

struct Entry {
    serial: u64,
    chat: u64,
    alert: Alert,
    web: bool,
    id: String,
    time: String,
    date: String,
}

#[derive(Default)]
pub(super) struct History {
    next: u64,
    entries: VecDeque<Entry>,
    panel: Weak<Panel>,
}

impl History {
    pub(super) fn reset(&mut self) -> Option<gtk::Window> {
        // Never reuse a serial, including after logout. A queued click on a
        // removed alert must not navigate in the new account.
        self.entries.clear();
        std::mem::take(&mut self.panel).upgrade()?.window.upgrade()
    }
    pub(super) fn window(&self) -> Option<gtk::Window> {
        self.panel.upgrade()?.window.upgrade()
    }
    fn push(&mut self, alert: Alert, web: bool, id: &str) -> Option<&Entry> {
        if !inbox::valid_id(id) {
            return None;
        }
        let now = glib::DateTime::now_local().ok()?;
        self.next += 1;
        let chat = self
            .entries
            .iter()
            .find(|e| e.web == web && e.id == id)
            .map_or(self.next, |e| e.chat);
        self.entries.push_front(Entry {
            serial: self.next,
            chat,
            alert,
            web,
            id: id.into(),
            time: now.format("%H:%M").ok()?.into(),
            date: now.format("%d %b").ok()?.into(),
        });
        self.entries.truncate(LIMIT);
        self.entries.front()
    }
    pub(super) fn record(&mut self, c: &Client, alert: Alert, web: bool, id: &str) -> Option<u64> {
        let panel = self.panel.upgrade();
        let entry = self.push(alert, web, id)?;
        if let Some(panel) = panel {
            panel.prepend(c, entry);
            panel.filter();
        }
        Some(entry.serial)
    }
    pub(super) fn target(&self, serial: u64) -> Option<(bool, String)> {
        self.entries
            .iter()
            .find(|e| e.serial == serial)
            .map(|e| (e.web, e.id.clone()))
    }
}

impl Client {
    pub fn show_activity(&self) {
        if !self.foreground {
            return;
        }
        let router = &self.active.receipts.alerts.0;
        router.borrow_mut().banner = None;
        let open = router.borrow().history.window();
        if let Some(window) = open {
            window.present();
            return;
        }
        let (window, panel) = Panel::build(self);
        {
            let mut routes = router.borrow_mut();
            for entry in routes.history.entries.iter().rev() {
                panel.prepend(self, entry);
            }
            routes.history.panel = Rc::downgrade(&panel);
        }
        panel.filter();
        window.present();
        panel.search.grab_focus();
    }

    pub fn open_alert(&mut self, serial: u64) {
        if !self.foreground {
            return;
        }
        let target = self
            .active
            .receipts
            .alerts
            .0
            .borrow()
            .history
            .target(serial);
        if let Some((web, id)) = target {
            let current = if web { &self.web.id } else { &self.active.id };
            if self.web.active == web && current.as_ref() == Some(&id) {
                self.active.receipts.revisit(web, Some(&id));
            }
            self.reveal(web, &id, None);
            if !web && !self.web.active && self.active.id.as_ref() == Some(&id) {
                self.ui.questions.focus();
            }
        }
    }
}

struct Row {
    button: gtk::Button,
    category: usize,
    text: String,
}

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    tx: Sender,
    search: gtk::Entry,
    filters: [gtk::ToggleButton; 4],
    list: gtk::Box,
    rows: RefCell<VecDeque<Row>>,
    empty: gtk::Label,
    clear: gtk::Button,
}

impl Panel {
    fn build(c: &Client) -> (gtk::Window, Rc<Self>) {
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Activity")
            .default_width(634)
            .default_height(452)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(28);
        let head = gtk::Box::new(H, 10);
        head.append(&ui::label("ACTIVITY   /", "section"));
        let search = gtk::Entry::builder()
            .placeholder_text("Filter by chat or event")
            .hexpand(true)
            .build();
        search.add_css_class("task-search");
        head.append(&search);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);
        let bar = gtk::Box::new(H, 6);
        bar.set_homogeneous(true);
        let filters = FILTERS.map(|label| {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("task-filter");
            bar.append(&b);
            b
        });
        for filter in &filters[1..] {
            filter.set_group(Some(&filters[0]));
        }
        filters[0].set_active(true);
        body.append(&bar);
        let list = gtk::Box::new(V, 5);
        list.set_margin_end(7);
        let empty = ui::label("", "minor");
        empty.set_margin_top(18);
        list.append(&empty);
        body.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .min_content_height(120)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&list)
                .build(),
        );
        let foot = gtk::Box::new(H, 6);
        let note = ui::short("Last 100 alerts in this window  ·  Select to open chat");
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        foot.append(&note);
        let clear = gtk::Button::with_label("Clear list");
        clear.add_css_class("task-filter");
        clear.set_tooltip_text(Some(
            "Clear all activity here. Unread markers stay in Recent.",
        ));
        foot.append(&clear);
        body.append(&foot);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let p = Rc::new(Self {
            window: window.downgrade(),
            tx: c.active.tx.clone(),
            search,
            filters,
            list,
            rows: RefCell::default(),
            empty,
            clear,
        });
        let weak = Rc::downgrade(&p);
        let routes = Rc::downgrade(&c.active.receipts.alerts.0);
        p.clear.connect_clicked(move |_| {
            if let Some(panel) = weak.upgrade()
                && let Some(router) = routes.upgrade()
            {
                let mut routes = router.borrow_mut();
                if !routes.history.panel.ptr_eq(&weak) {
                    return;
                }
                routes.history.entries.clear();
                drop(routes);
                for row in panel.rows.borrow_mut().drain(..) {
                    panel.list.remove(&row.button);
                }
                panel.filter();
                panel.search.grab_focus();
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_changed(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.filter()
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_activate(move |_| {
            if let Some(panel) = weak.upgrade()
                && let Some(row) = panel.rows.borrow().iter().find(|r| r.button.get_visible())
            {
                row.button.emit_clicked();
            }
        });
        for b in &p.filters {
            let weak = Rc::downgrade(&p);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(panel) = weak.upgrade()
                {
                    panel.filter()
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(window) = weak.upgrade()
            {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        // Keep the panel alive exactly while its owning window is open.
        let hold = p.clone();
        window.connect_close_request(move |_| {
            hold.window.set(None);
            glib::Propagation::Proceed
        });
        (window, p)
    }
    fn prepend(&self, c: &Client, e: &Entry) {
        let button = gtk::Button::new();
        button.add_css_class("task-entry");
        let (category, text) = match e.alert {
            Alert::Question => (1, "Question received"),
            Alert::Approval => (2, "Permission requested"),
            Alert::Denied => (2, "Auto review denied a request"),
            _ => (3, e.alert.message().1),
        };
        if category != 3 {
            button.add_css_class("task-waiting")
        }
        let service = if e.web { "ChatGPT" } else { "Codex" };
        let name = c
            .chats
            .iter()
            .find(|r| inbox::web(r) == e.web && r["id"] == e.id)
            .and_then(|r| r["name"].as_str())
            .and_then(|s| s.trim().lines().next())
            .map(|s| s.chars().take(110).collect::<String>())
            .unwrap_or_else(|| format!("{service} chat {}", e.chat));
        let content = gtk::Box::new(H, 14);
        let stamp = gtk::Box::new(V, 3);
        stamp.append(&ui::label(&e.time, "title"));
        let date = ui::label(&e.date, "minor");
        date.set_width_chars(7);
        stamp.append(&date);
        content.append(&stamp);
        content.append(&icons::icon(if e.web {
            "product-chat"
        } else {
            "product-codex"
        }));
        let labels = gtk::Box::new(V, 3);
        let event = ui::label(
            text,
            match e.alert {
                Alert::Failed
                | Alert::Denied
                | Alert::Disconnected
                | Alert::GoalBlocked
                | Alert::GoalLimit
                | Alert::Limit => "error",
                _ => "section",
            },
        );
        labels.append(&event);
        let title = ui::short(&name);
        labels.append(&title);
        content.append(&labels);
        content.append(&icons::icon("go-next-symbolic"));
        button.set_child(Some(&content));
        button.set_tooltip_text(Some(&format!("Open {service}  ·  {name}")));
        let sender = self.tx.clone();
        let serial = e.serial;
        let window = self.window.clone();
        button.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                window.close();
                emit(&sender, Event::OpenAlert(serial))
            }
        });
        self.list.prepend(&button);
        let mut rows = self.rows.borrow_mut();
        rows.push_front(Row {
            button,
            category,
            text: format!("{service} {name} {text}").to_lowercase(),
        });
        if rows.len() > LIMIT
            && let Some(old) = rows.pop_back()
        {
            self.list.remove(&old.button);
        }
    }

    fn filter(&self) {
        let active = self
            .filters
            .iter()
            .position(|b| b.is_active())
            .unwrap_or_default();
        let query = self.search.text().trim().to_lowercase();
        let mut counts = [0usize; 4];
        let rows = self.rows.borrow();
        for row in rows.iter() {
            let found = row.text.contains(&query);
            if found {
                counts[0] += 1;
                counts[row.category] += 1;
            }
            row.button
                .set_visible(found && (active == 0 || active == row.category));
        }
        for (i, b) in self.filters.iter().enumerate() {
            b.set_label(&format!("{} {}", FILTERS[i], counts[i]));
        }
        self.empty.set_text(if rows.is_empty() {
            "No alerts in this window yet"
        } else {
            "No matching alerts"
        });
        self.empty.set_visible(counts[active] == 0);
        self.clear.set_sensitive(!rows.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_expires_old_alerts_and_never_uses_an_index_as_a_target() {
        let mut history = History::default();
        let oldest = history.push(Alert::Question, false, "a").unwrap().serial;
        for _ in 0..LIMIT {
            history.push(Alert::Done, true, "b");
        }
        assert_eq!(history.entries.len(), LIMIT);
        assert!(history.target(oldest).is_none());
        assert_eq!(history.target(oldest + 1), Some((true, "b".into())));
        assert!(history.push(Alert::Approval, false, "").is_none());
    }
    #[test]
    fn same_id_in_two_services_stays_distinct_and_logout_retires_clicks() {
        let r = super::super::Router::default();
        let fork = r.clone();
        {
            let history = &mut r.0.borrow_mut().history;
            history.push(Alert::Approval, false, "a");
            history.push(Alert::Done, true, "a");
            history.push(Alert::Failed, false, "a");
            assert_eq!(history.entries[0].chat, history.entries[2].chat);
            assert_ne!(history.entries[0].chat, history.entries[1].chat);
        }
        // A notification daemon restart does not sign out this window.
        fork.0.borrow_mut().invalidate();
        assert_eq!(r.0.borrow().history.target(2), Some((true, "a".into())));
        r.reset();
        let history = &mut fork.0.borrow_mut().history;
        assert!(history.entries.is_empty());
        history.push(Alert::Question, false, "new");
        assert!(history.target(1).is_none());
        assert_eq!(history.target(4), Some((false, "new".into())));
    }
}
