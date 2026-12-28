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
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    rc::{Rc, Weak},
};

const LIMIT: usize = 100;
const FILTERS: [&str; 5] = ["All", "Questions", "Permissions", "Results", "Issues"];

impl Alert {
    fn issue(self) -> bool {
        matches!(
            self,
            Self::Failed
                | Self::Denied
                | Self::Disconnected
                | Self::GoalBlocked
                | Self::GoalLimit
                | Self::Limit
        )
    }

    fn category(self) -> usize {
        match self {
            Self::Question => 1,
            Self::Approval | Self::Denied => 2,
            _ => 3,
        }
    }
}

// Newest first. Deduplicate independently in every tab, *after* applying
// the query. A completion must not hide an earlier question in Questions.
#[derive(Default)]
struct Matches {
    counts: [usize; FILTERS.len()],
    visible: Vec<u64>,
    totals: HashMap<u64, usize>,
}

fn matches<'a>(
    rows: impl Iterator<Item = (u64, u64, Alert, bool, &'a str)>,
    tab: usize,
    query: &str,
    unread_only: bool,
    grouped: bool,
) -> Matches {
    let mut result = Matches::default();
    let mut seen = HashSet::new();
    let query = query.to_lowercase();
    for (serial, chat, alert, unread, text) in rows {
        if (unread_only && !unread) || !query.split_whitespace().all(|word| text.contains(word)) {
            continue;
        }
        for i in [Some(0), Some(alert.category()), alert.issue().then_some(4)]
            .into_iter()
            .flatten()
        {
            if i == tab {
                *result.totals.entry(chat).or_default() += 1;
            }
            if !grouped || seen.insert((i, chat)) {
                result.counts[i] += 1;
                if tab == i {
                    result.visible.push(serial);
                }
            }
        }
    }
    result
}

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
    pub(super) fn forget_web(&mut self, id: &str) -> Option<gtk::Window> {
        let before = self.entries.len();
        self.entries.retain(|entry| !entry.web || entry.id != id);
        if self.entries.len() == before {
            return None;
        }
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
            panel.filter(false);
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
    pub fn refresh_activity(&self) {
        let panel = self
            .active
            .receipts
            .alerts
            .0
            .borrow()
            .history
            .panel
            .upgrade();
        if let Some(panel) = panel {
            panel.refresh(self);
        }
    }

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
        panel.filter(true);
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
    serial: u64,
    chat: u64,
    alert: Alert,
    unread: gtk::Label,
    count: gtk::Label,
    arrow: gtk::DrawingArea,
    text: String,
}

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    tx: Sender,
    search: gtk::Entry,
    filters: [gtk::ToggleButton; FILTERS.len()],
    unread: gtk::ToggleButton,
    grouped: gtk::ToggleButton,
    note: gtk::Label,
    scroll: gtk::ScrolledWindow,
    selected: Cell<Option<u64>>,
    list: gtk::Box,
    rows: RefCell<VecDeque<Row>>,
    empty: gtk::Label,
    clear: gtk::Button,
}

impl Panel {
    fn refresh(&self, c: &Client) {
        let changed = {
            let routes = c.active.receipts.alerts.0.borrow();
            let mut unread = HashMap::new();
            let mut changed = false;
            for (row, entry) in self.rows.borrow().iter().zip(&routes.history.entries) {
                debug_assert_eq!(row.serial, entry.serial);
                let state = *unread
                    .entry(entry.chat)
                    .or_insert_with(|| c.active.receipts.unread(entry.web, &entry.id));
                if state != row.unread.get_visible() {
                    row.unread.set_visible(state);
                    changed = true;
                }
            }
            changed
        };
        if changed && self.unread.is_active() {
            self.filter(false);
        }
    }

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
            .max_length(256)
            .hexpand(true)
            .build();
        search.add_css_class("task-search");
        search.set_tooltip_text(Some(
            "Match words in the title, service or event  ·  Ctrl F",
        ));
        head.append(&search);
        let grouped = gtk::ToggleButton::with_label("By chat");
        grouped.set_tooltip_text(Some(
            "Latest matching alert per chat, with the number of matches",
        ));
        let unread = gtk::ToggleButton::with_label("Unread");
        unread.set_tooltip_text(Some("Only show alerts from chats still marked unread"));
        for b in [&grouped, &unread] {
            b.add_css_class("task-filter");
            head.append(b);
        }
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
        let filters = FILTERS.map(|label| {
            let b = gtk::ToggleButton::with_label(label);
            b.set_hexpand(true);
            b.add_css_class("task-filter");
            bar.append(&b);
            b
        });
        filters[4].set_tooltip_text(Some(
            "Failures, denials, disconnects, blocked goals and limits",
        ));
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
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(120)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        body.append(&scroll);
        let foot = gtk::Box::new(H, 6);
        let note = ui::short("");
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
            unread,
            grouped,
            selected: Cell::new(None),
            scroll,
            note,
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
                panel.filter(true);
                panel.search.grab_focus();
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_changed(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.filter(true)
            }
        });
        let weak = Rc::downgrade(&p);
        p.search.connect_activate(move |_| {
            if let Some(panel) = weak.upgrade()
                && let Some(row) = panel
                    .rows
                    .borrow()
                    .iter()
                    .find(|r| Some(r.serial) == panel.selected.get() && r.button.get_visible())
            {
                row.button.emit_clicked();
            }
        });
        for b in p.filters.iter().chain([&p.unread, &p.grouped]) {
            let weak = Rc::downgrade(&p);
            b.connect_toggled(move |b| {
                if let Some(panel) = weak.upgrade()
                    && (b.is_active() || b == &panel.unread || b == &panel.grouped)
                {
                    panel.filter(true);
                    panel.search.grab_focus_without_selecting();
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&p);
        keys.connect_key_pressed(move |_, k, _, mods| {
            let Some(p) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if k == gdk::Key::Escape {
                if let Some(window) = p.window.upgrade() {
                    window.close();
                }
            } else if k == gdk::Key::f && mods.contains(gdk::ModifierType::CONTROL_MASK) {
                p.search.grab_focus();
                p.search.select_region(0, -1);
            } else if !mods.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            ) {
                match k {
                    gdk::Key::Up => p.step(-1),
                    gdk::Key::Down => p.step(1),
                    gdk::Key::Page_Up => p.step(-4),
                    gdk::Key::Page_Down => p.step(4),
                    _ => return glib::Propagation::Proceed,
                }
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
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
        let text = match e.alert {
            Alert::Question => "Question received",
            _ => e.alert.message().1,
        };
        if e.alert.category() != 3 {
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
        let event = ui::label(text, if e.alert.issue() { "error" } else { "section" });
        labels.append(&event);
        let title = ui::short(&name);
        labels.append(&title);
        content.append(&labels);
        let count = ui::label("", "minor");
        count.set_visible(false);
        content.append(&count);
        let unread = ui::label("", "minor");
        unread.set_markup("<span foreground='#ffb36b' weight='bold'>UNREAD</span>");
        unread.set_visible(c.active.receipts.unread(e.web, &e.id));
        content.append(&unread);
        let arrow = icons::icon("go-next-symbolic");
        content.append(&arrow);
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
            serial: e.serial,
            chat: e.chat,
            alert: e.alert,
            count,
            unread,
            arrow,
            text: format!(
                "{service} {name} {text} {} {}",
                e.alert.message().0,
                FILTERS[e.alert.category()]
            )
            .to_lowercase(),
        });
        if rows.len() > LIMIT
            && let Some(old) = rows.pop_back()
        {
            self.list.remove(&old.button);
        }
    }

    fn filter(&self, reset: bool) {
        let tab = self
            .filters
            .iter()
            .position(|b| b.is_active())
            .unwrap_or_default();
        let grouped = self.grouped.is_active();
        let rows = self.rows.borrow();
        let result = matches(
            rows.iter().map(|r| {
                (
                    r.serial,
                    r.chat,
                    r.alert,
                    r.unread.get_visible(),
                    r.text.as_str(),
                )
            }),
            tab,
            &self.search.text(),
            self.unread.is_active(),
            grouped,
        );
        let previous = if reset { None } else { self.selected.get() };
        let chat = previous
            .and_then(|id| rows.iter().find(|r| r.serial == id))
            .map(|r| r.chat);
        let mut visible = result.visible.iter().copied().peekable();
        let mut same_chat = None;
        for row in rows.iter() {
            let shown = visible.next_if_eq(&row.serial).is_some();
            row.button.set_visible(shown);
            if shown {
                if grouped && Some(row.chat) == chat {
                    same_chat = Some(row.serial);
                }
                let n = result.totals[&row.chat];
                row.count.set_visible(grouped && n > 1);
                if grouped && n > 1 {
                    row.count.set_text(&format!("× {n}"));
                }
            }
        }
        let selected = previous
            .filter(|id| result.visible.contains(id))
            .or(same_chat)
            .or_else(|| result.visible.first().copied());
        self.select(selected, !reset && previous.is_some());
        if reset {
            self.scroll.vadjustment().set_value(0.);
        }
        for (i, b) in self.filters.iter().enumerate() {
            b.set_label(&format!("{} {}", FILTERS[i], result.counts[i]));
        }
        self.empty.set_text(if rows.is_empty() {
            "No alerts in this window yet"
        } else {
            "No matching alerts"
        });
        self.empty.set_visible(result.visible.is_empty());
        self.clear.set_sensitive(!rows.is_empty());
    }

    fn step(&self, delta: i32) {
        let rows = self.rows.borrow();
        let items: Vec<_> = rows.iter().filter(|r| r.button.get_visible()).collect();
        if items.is_empty() {
            return;
        }
        let current = items
            .iter()
            .position(|r| r.button.has_focus())
            .or_else(|| {
                items
                    .iter()
                    .position(|r| Some(r.serial) == self.selected.get())
            })
            .unwrap_or_default() as i32;
        let n = items.len() as i32;
        let next = if delta.abs() == 1 {
            (current + delta).rem_euclid(n)
        } else {
            (current + delta).clamp(0, n - 1)
        };
        self.search.grab_focus_without_selecting();
        self.select(Some(items[next as usize].serial), true);
    }

    fn select(&self, serial: Option<u64>, reveal: bool) {
        self.selected.set(serial);
        let mut pos = 0;
        let mut n = 0;
        for row in self.rows.borrow().iter() {
            if !row.button.get_visible() {
                continue;
            }
            n += 1;
            let selected = Some(row.serial) == serial;
            row.arrow.set_opacity(if selected { 1.0 } else { 0.25 });
            if selected {
                pos = n;
            }
            if selected && reveal {
                row.button.add_css_class("review-selection");
                let scroll = self.scroll.downgrade();
                let list = self.list.downgrade();
                row.button.add_tick_callback(move |button, _| {
                    if button.has_css_class("review-selection")
                        && button.get_visible()
                        && let (Some(scroll), Some(list)) = (scroll.upgrade(), list.upgrade())
                        && let Some(rect) = button.compute_bounds(&list)
                    {
                        scroll
                            .vadjustment()
                            .clamp_page(f64::from(rect.y()), f64::from(rect.y() + rect.height()));
                    }
                    glib::ControlFlow::Break
                });
            } else {
                row.button.remove_css_class("review-selection");
            }
        }
        self.note.set_text(&format!(
            "{pos} / {n}    ↑ ↓  Select    Enter  Open    Ctrl F  Search"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_selects_latest_match_in_each_category_and_counts_chats() {
        let rows = [
            (5, 1, Alert::Done, true, "codex print task completed"),
            (4, 2, Alert::Denied, false, "codex review denied"),
            (3, 1, Alert::Failed, true, "codex print task failed"),
            (2, 1, Alert::Question, true, "codex print question received"),
            (
                1,
                1,
                Alert::Approval,
                true,
                "codex print permission requested",
            ),
        ];
        let all = matches(rows.into_iter(), 0, "", false, true);
        assert_eq!(all.counts, [2, 1, 2, 1, 2]);
        assert_eq!(all.visible, [5, 4]);
        assert_eq!(all.totals[&1], 4);
        assert_eq!(matches(rows.into_iter(), 1, "", false, true).visible, [2]);
        assert_eq!(
            matches(rows.into_iter(), 4, "", false, true).visible,
            [4, 3]
        );
        assert_eq!(
            matches(rows.into_iter(), 0, "  FaIl  print ", true, true).visible,
            [3]
        );
        assert_eq!(
            matches(rows.into_iter(), 0, "", true, false).visible,
            [5, 3, 2, 1]
        );
        assert_eq!(
            matches(rows.into_iter(), 0, "denied", true, true).counts,
            [0; 5]
        );
    }

    #[test]
    fn issues_cover_disruptions_and_denials_but_exclude_success_and_waiting() {
        for alert in [
            Alert::Failed,
            Alert::Disconnected,
            Alert::Limit,
            Alert::GoalBlocked,
            Alert::GoalLimit,
            Alert::Denied,
        ] {
            assert!(alert.issue());
        }
        for alert in [
            Alert::Done,
            Alert::GoalDone,
            Alert::Question,
            Alert::Approval,
        ] {
            assert!(!alert.issue());
        }
    }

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
