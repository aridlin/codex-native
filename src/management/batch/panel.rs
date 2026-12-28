use super::{Action, Client, Entry, Event, Mode, Outcome, Rc, Run, VecDeque, emit};
use crate::{
    Sender,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Select,
    Review,
    Running,
    Done,
}

struct Line {
    check: gtk::CheckButton,
    hint: gtk::Label,
    key: String,
}

pub(super) struct Sheet {
    pub window: gtk::Window,
    pub entries: Vec<Entry>,
    lines: Vec<Line>,
    tx: Sender,
    version: u64,
    page: Cell<Page>,
    updating: Cell<bool>,
    entry: gtk::SearchEntry,
    tools: gtk::Box,
    action: gtk::DropDown,
    archived: bool,
    note: gtk::Label,
    caption: gtk::Label,
    list: gtk::ScrolledWindow,
    back: gtk::Button,
    next: gtk::Button,
    select: gtk::Button,
    clear: gtk::Button,
}

fn button(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}
impl Sheet {
    pub fn new(c: &Client, entries: Vec<Entry>, version: u64) -> Rc<Self> {
        let archived = c.inbox.archived;
        let window = gtk::Window::builder()
            .title("Select chats")
            .default_width(640)
            .default_height(456)
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .build();
        let body = gtk::Box::new(V, 8);
        for f in [
            gtk::Box::set_margin_top,
            gtk::Box::set_margin_bottom,
            gtk::Box::set_margin_start,
            gtk::Box::set_margin_end,
        ] {
            f(&body, 14);
        }
        let head = gtk::Box::new(H, 10);
        let caption = ui::short("");
        caption.add_css_class("section");
        head.append(&caption);
        let action = gtk::DropDown::from_strings(if archived {
            &["Restore"]
        } else {
            &["Archive", "Mark read", "Mark unread"]
        });
        action.update_property(&[gtk::accessible::Property::Label(
            "Action for selected chats",
        )]);
        action.set_sensitive(!archived);
        head.append(&action);
        body.append(&head);
        let tools = gtk::Box::new(H, 6);
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Filter these chats"));
        entry.set_hexpand(true);
        entry.set_search_delay(0);
        let select = button("Select shown", Style::Key);
        let clear = button("Clear", Style::Key);
        tools.append(&entry);
        tools.append(&select);
        tools.append(&clear);
        body.append(&tools);
        let rows = gtk::Box::new(V, 2);
        let mut lines = vec![];
        for item in &entries {
            let check = gtk::CheckButton::new();
            check.add_css_class("batch-chat");
            let line = gtk::Box::new(H, 9);
            line.append(&ui::product_icon(item.web));
            let name = ui::short(&item.name);
            name.set_single_line_mode(true);
            line.append(&name);
            let hint = ui::label("", "minor");
            line.append(&hint);
            check.set_child(Some(&line));
            let folder = item
                .target
                .as_ref()
                .map(|t| t.cwd.as_str())
                .unwrap_or("ChatGPT");
            let details = format!("{}\n{}\n{}", item.name, folder.replace('\0', "�"), item.id);
            check.set_tooltip_text(Some(&details));
            check.update_property(&[gtk::accessible::Property::Label(&item.name)]);
            rows.append(&check);
            lines.push(Line {
                check,
                hint,
                key: details.to_lowercase(),
            });
        }
        let list = gtk::ScrolledWindow::builder()
            .child(&rows)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(138)
            .build();
        let frame = press::plate(&list, &rows, Style::Panel);
        frame.set_vexpand(true);
        body.append(&frame);
        let note = ui::label("", "minor");
        note.set_wrap(true);
        note.set_max_width_chars(72);
        note.set_lines(3);
        body.append(&note);
        let foot = gtk::Box::new(H, 8);
        let back = button("Close", Style::Key);
        let next = button("Review", Style::Primary);
        let gap = gtk::Box::new(H, 0);
        gap.set_hexpand(true);
        foot.append(&back);
        foot.append(&gap);
        foot.append(&next);
        body.append(&foot);
        window.set_child(Some(&body));
        let sheet = Rc::new(Self {
            window,
            entries,
            lines,
            tx: c.active.tx.clone(),
            version,
            page: Cell::new(Page::Select),
            updating: Cell::new(false),
            entry,
            tools,
            action,
            archived,
            note,
            caption,
            list,
            back,
            next,
            select,
            clear,
        });
        sheet.connect();
        sheet.refresh();
        sheet.window.present();
        sheet.entry.grab_focus();
        sheet
    }

    fn mode(&self) -> Mode {
        if self.archived {
            Mode::Restore
        } else {
            match self.action.selected() {
                1 => Mode::Read,
                2 => Mode::Unread,
                _ => Mode::Archive,
            }
        }
    }

    fn event(&self, a: Action) {
        emit(&self.tx, Event::Select(a));
    }

    fn connect(self: &Rc<Self>) {
        for line in &self.lines {
            let view = Rc::downgrade(self);
            line.check.connect_toggled(move |_| {
                if let Some(s) = view.upgrade()
                    && !s.updating.get()
                {
                    s.count();
                }
            });
        }
        let view = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(s) = view.upgrade() {
                s.refresh();
            }
        });
        let view = Rc::downgrade(self);
        self.action.connect_selected_notify(move |_| {
            if let Some(s) = view.upgrade() {
                s.choose(false);
                s.refresh();
            }
        });
        for (button, active) in [(&self.select, true), (&self.clear, false)] {
            let view = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(s) = view.upgrade() {
                    s.choose(active);
                }
            });
        }
        let view = Rc::downgrade(self);
        self.back.connect_clicked(move |_| {
            if let Some(s) = view.upgrade() {
                s.back();
            }
        });
        let view = Rc::downgrade(self);
        self.next.connect_clicked(move |_| {
            if let Some(s) = view.upgrade() {
                s.next();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let view = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(s) = view.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gdk::Key::Escape {
                s.back();
            } else if key == gdk::Key::f
                && mods.contains(gdk::ModifierType::CONTROL_MASK)
                && s.page.get() == Page::Select
            {
                s.entry.grab_focus();
                s.entry.select_region(0, -1);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
        let view = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(s) = view.upgrade() {
                s.event(Action::Close(s.version));
            }
            glib::Propagation::Stop
        });
    }
    fn choose(&self, active: bool) {
        if self.page.get() != Page::Select {
            return;
        }
        self.updating.set(true);
        for line in &self.lines {
            if !active || (line.check.get_visible() && line.check.is_sensitive()) {
                line.check.set_active(active);
            }
        }
        self.updating.set(false);
        self.count();
    }

    fn refresh(&self) {
        let page = self.page.get();
        let mode = self.mode();
        let needle = self.entry.text().trim().to_lowercase();
        let selecting = page == Page::Select;
        let mut available = 0;
        for (item, line) in self.entries.iter().zip(&self.lines) {
            let reason = item.reason(mode);
            let visible = if selecting {
                line.key.contains(&needle)
            } else {
                line.check.is_active()
            };
            line.check.set_visible(visible);
            line.check.set_sensitive(reason.is_none());
            line.check.set_focusable(selecting);
            line.check.set_can_target(selecting);
            if visible && reason.is_none() {
                available += 1;
            }
            line.hint.set_text(reason.unwrap_or(if item.unread {
                "Unread"
            } else if item.web {
                "ChatGPT"
            } else {
                "Codex"
            }));
            if item.unread {
                line.check.add_css_class("unseen");
            }
        }
        self.select.set_sensitive(available > 0);
        self.tools.set_visible(selecting);
        self.action.set_visible(selecting);
        self.list.vadjustment().set_value(0.);
        self.count();
    }
    fn count(&self) {
        if self.page.get() != Page::Select {
            return;
        }
        let mut count = 0;
        let mut hidden = 0;
        for line in &self.lines {
            if line.check.is_active() {
                count += 1;
                if !line.check.get_visible() {
                    hidden += 1;
                }
            }
        }
        let total = self.entries.len();
        self.caption
            .set_text(&format!("SELECT CHATS   /   {count} OF {total}"));
        self.note.set_text(&if hidden>0 {
            format!("{hidden} selected outside this filter. Review shows the entire selection.")
        } else if !self.lines.iter().any(|l|l.check.get_visible()){
            "No matching chats. Try a different title or folder.".into()
        } else {
            match self.mode(){
                Mode::Archive=>"Archive idle Codex chats from this view. Chats with drafts or active tasks stay in Recent.",
                Mode::Restore=>"Restore selected Codex chats to Recent without opening them.",
                _=>"Codex syncs read markers where supported. Other changes apply in this session.",
            }.into()
        });
        self.next.set_sensitive(count > 0);
        self.clear.set_sensitive(count > 0);
    }
    fn back(&self) {
        match self.page.get() {
            Page::Review => {
                self.page.set(Page::Select);
                self.refresh();
                press::key(&self.back, &ui::label("Close", "action"), Style::Key);
                self.next.remove_css_class("danger");
                press::key(&self.next, &ui::label("Review", "action"), Style::Primary);
            }
            _ => self.event(Action::Close(self.version)),
        }
    }
    fn next(&self) {
        match self.page.get() {
            Page::Select => {
                let mode = self.mode();
                self.page.set(Page::Review);
                self.refresh();
                let count = self.lines.iter().filter(|l| l.check.is_active()).count();
                self.caption.set_text(&format!(
                    "REVIEW   /   {}   ·   {count}",
                    mode.verb().to_uppercase()
                ));
                self.note.set_text(match mode{
                    Mode::Archive=>"Move the selected chats out of Recent? Files stay in place. Restore chats from Archive.",
                    Mode::Restore=>"Return the selected chats to Recent? The current conversation stays open.",
                    Mode::Read=>"Clear unread markers for these chats without opening them?",
                    Mode::Unread=>"Mark these conversations unread until you visit them again?",
                });
                press::key(&self.back, &ui::label("Back", "action"), Style::Key);
                self.next.remove_css_class("primary");
                press::key(
                    &self.next,
                    &ui::label(mode.verb(), "action"),
                    if mode == Mode::Archive {
                        Style::Danger
                    } else {
                        Style::Primary
                    },
                );
                self.back.grab_focus();
            }
            Page::Review => {
                self.page.set(Page::Running);
                self.next.set_visible(false);
                press::key(&self.back, &ui::label("Stop", "action"), Style::Key);
                self.event(Action::Begin(self.version));
            }
            _ => {}
        }
    }
    pub fn confirmed(&self) -> Option<(Mode, VecDeque<usize>)> {
        if self.page.get() != Page::Running {
            return None;
        }
        let mode = self.mode();
        let indices: VecDeque<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(i, l)| l.check.is_active() && self.entries[*i].reason(mode).is_none())
            .map(|(i, _)| i)
            .collect();
        (!indices.is_empty()).then_some((mode, indices))
    }
    pub fn progress(&self, index: usize, left: usize) {
        self.caption.set_text(&format!(
            "{}   /   {left} LEFT",
            self.mode().verb().to_uppercase()
        ));
        self.note
            .set_text("Close or stop to leave the remaining chats unchanged.");
        self.lines[index].hint.set_text("Checking…");
    }
    pub fn record(&self, index: usize, result: Outcome) {
        let line = &self.lines[index];
        line.hint.set_text(match result {
            Outcome::Applied => "Done",
            Outcome::Skipped => "Skipped",
            Outcome::Unconfirmed => "Unconfirmed",
        });
    }
    pub fn stopping(&self) {
        self.note.set_text("Stopping after the current request…");
        self.back.set_sensitive(false);
    }
    pub fn finish(&self, run: &Run) {
        self.page.set(Page::Done);
        self.caption.set_text(&format!(
            "{}   /   {} CHANGED   ·   {} SKIPPED   ·   {} UNCONFIRMED",
            if run.stopped { "STOPPED" } else { "DONE" },
            run.applied,
            run.skipped,
            run.failed
        ));
        for &idx in &run.todo {
            self.lines[idx].hint.set_text("Stopped");
        }
        self.note.set_text(if run.failed > 0 {
            "Codex could not confirm every change. Refresh the list before trying again."
        } else if run.skipped > 0 {
            "Skipped chats changed or became busy during review."
        } else if run.stopped {
            "Stopped. Earlier changes still apply."
        } else {
            match run.mode {
                Mode::Archive => "Archived chats can be restored from Archive.",
                Mode::Restore => "Restored chats are back in Recent.",
                Mode::Read => "Read markers cleared.",
                Mode::Unread => "Selected chats marked unread.",
            }
        });
        self.back.set_sensitive(true);
        press::key(&self.back, &ui::label("Close", "action"), Style::Primary);
        self.back.grab_focus();
    }
}
