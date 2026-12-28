//! Keep keyboard focus in the editor. Completing a command never submits
//! pasted text or treats an absolute path as a command with an argument.
use crate::{Event, Sender, emit, ui};
use gtk::{gdk, prelude::*};
use std::{cell::Cell, rc::Rc};

pub const COMMANDS: &[(&str, &str)] = &[
    ("/plan", "Explore a task before implementing it"),
    ("/default", "Return to the normal workflow"),
    ("/usage", "Inspect allowance and token history"),
    ("/status", "See the model, folder and usage"),
    ("/model", "Choose a model and reasoning level"),
    ("/goal", "Set or manage a persistent goal"),
    ("/review", "Ask Codex for a code review"),
    ("/diff", "Inspect the last patch"),
    ("/files", "Browse the chat folder"),
    ("/artifacts", "Find and save files from this chat"),
    ("/prompts", "Save and reuse prompts in your draft"),
    (
        "/dictate",
        "Turn speech into an editable draft on this computer",
    ),
    ("/drafts", "Return to an unsent message"),
    ("/tabs", "Find open and recently closed tabs"),
    ("/serverqueue", "Review messages held by the server"),
    ("/export", "Save this Codex chat as Markdown or PDF"),
    ("/sections", "Organize and filter Codex chats"),
    ("/manage", "Select chats to mark, archive or restore"),
    ("/skills", "Choose an installed skill"),
    ("/skillslist", "Manage skills for this folder"),
    ("/resources", "Browse shared MCP resources"),
    ("/mcp", "Browse servers and tools"),
    ("/apps", "Mention a connected app"),
    ("/plugins", "Browse installed plugins and skills"),
    ("/actions", "Find actions and keyboard shortcuts"),
    ("/activity", "Revisit alerts in this window"),
    ("/approvals", "Check requests and Auto review decisions"),
    (
        "/progress",
        "View elapsed time, task steps and recent tools",
    ),
    ("/tasks", "See waiting, active and unread chats"),
    ("/queue", "Manage queued follow-ups"),
    ("/bookmarks", "Open a bookmarked Codex reply"),
    ("/jump", "Jump to a message in this chat"),
    ("/agents", "Inspect delegated tasks and messages"),
    ("/changes", "Review Git changes in this folder"),
    ("/worktrees", "Open or create a Git worktree"),
    ("/memory", "Manage memory for this chat"),
    ("/terminal", "Open an interactive terminal"),
    ("/terminals", "Manage background commands"),
    ("/fork", "Branch into a new conversation"),
    ("/compact", "Summarize context and keep history"),
    ("/new", "Open a new chat"),
    ("/help", "Show all commands"),
];

fn choices(text: &str) -> Vec<usize> {
    if !text.starts_with('/')
        || text.len() > 12
        || !text[1..].bytes().all(|v| v.is_ascii_lowercase())
    {
        return vec![];
    }
    COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| name.starts_with(text))
        .map(|(i, _)| i)
        .collect()
}

#[derive(Clone)]
pub struct Picker(Rc<Inner>);
struct Inner {
    popup: gtk::Popover,
    scroll: gtk::ScrolledWindow,
    buttons: Vec<gtk::Button>,
    selected: Cell<usize>,
    enabled: Cell<bool>,
    prompt: gtk::glib::WeakRef<gtk::TextView>,
    tx: Sender,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if self.popup.parent().is_some() {
            self.popup.unparent();
        }
    }
}

impl Picker {
    pub fn new(prompt: &gtk::TextView, anchor: &gtk::Box, tx: &Sender) -> Self {
        let popup = gtk::Popover::new();
        popup.set_autohide(false);
        popup.set_has_arrow(false);
        popup.set_focusable(false);
        popup.set_position(gtk::PositionType::Top);
        popup.set_parent(anchor);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.add_css_class("slash-palette");
        body.append(&ui::label("COMMANDS     ↑ ↓    ENTER    ESC", "section"));
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(317)
            .child(&rows)
            .build();
        body.append(&scroll);
        let mut buttons = vec![];
        for &(name, detail) in COMMANDS {
            let b = gtk::Button::new();
            b.set_focusable(false);
            b.set_focus_on_click(false);
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let label = ui::label(name, "section");
            label.set_width_chars(10);
            line.append(&label);
            line.append(&ui::label(detail, "minor"));
            b.set_child(Some(&line));
            b.update_property(&[gtk::accessible::Property::Label(name)]);
            rows.append(&b);
            buttons.push(b);
        }
        popup.set_child(Some(&body));
        let p = Rc::new(Inner {
            popup,
            scroll,
            buttons,
            selected: Cell::new(0),
            enabled: Cell::new(false),
            prompt: prompt.downgrade(),
            tx: tx.clone(),
        });
        for (i, b) in p.buttons.iter().enumerate() {
            let weak = Rc::downgrade(&p);
            b.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.choose(i, true);
                }
            });
        }
        let weak = Rc::downgrade(&p);
        prompt.buffer().connect_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.update();
            }
        });
        let weak = Rc::downgrade(&p);
        prompt.connect_has_focus_notify(move |q| {
            if !q.has_focus()
                && let Some(p) = weak.upgrade()
            {
                p.close();
            }
        });
        let weak = Rc::downgrade(&p);
        prompt.connect_unmap(move |_| {
            if let Some(p) = weak.upgrade() {
                p.close();
            }
        });
        Self(p)
    }
    pub fn enable(&self, enabled: bool) {
        if self.0.enabled.replace(enabled) && !enabled {
            self.0.close();
        }
    }
    pub fn handle(&self, k: gdk::Key, mods: gdk::ModifierType) -> bool {
        let p = &self.0;
        if !p.popup.is_visible() || !p.enabled.get() {
            return false;
        }
        if k == gdk::Key::Escape {
            p.close();
            return true;
        }
        if mods.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SHIFT_MASK,
        ) {
            return false;
        }
        let Some(q) = p.prompt.upgrade() else {
            return false;
        };
        let b = q.buffer();
        if b.has_selection() || b.cursor_position() != b.char_count() {
            p.close();
            return false;
        }
        let current = p.selected.get();
        match k {
            gdk::Key::Down | gdk::Key::Up => {
                let n = p.buttons.len();
                let step = if k == gdk::Key::Down { 1 } else { n - 1 };
                if let Some(next) = (1..=n)
                    .map(|d| (current + d * step) % n)
                    .find(|i| p.buttons[*i].is_visible())
                {
                    p.select(next);
                }
            }
            gdk::Key::Tab => p.choose(current, false),
            gdk::Key::Return | gdk::Key::KP_Enter => p.choose(current, true),
            gdk::Key::Left | gdk::Key::Home => {
                p.close();
                return false;
            }
            _ => return false,
        }
        true
    }
}
impl Inner {
    fn select(&self, index: usize) {
        self.buttons[self.selected.replace(index)].remove_css_class("highlight");
        let button = &self.buttons[index];
        button.add_css_class("highlight");
        if let Some(parent) = button.parent()
            && let Some(bounds) = button.compute_bounds(&parent)
        {
            self.scroll
                .vadjustment()
                .clamp_page(bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        }
    }
    fn close(&self) {
        if self.popup.is_visible() {
            self.popup.popdown();
        }
    }
    fn update(&self) {
        let Some(q) = self.prompt.upgrade() else {
            return;
        };
        let b = q.buffer();
        if !self.enabled.get()
            || !q.is_mapped()
            || !q.has_focus()
            || b.char_count() > 12
            || b.char_count() == 0
        {
            self.close();
            return;
        }
        let hits = choices(&ui::content(&q));
        let Some(&first) = hits.first() else {
            self.close();
            return;
        };
        for (i, button) in self.buttons.iter().enumerate() {
            button.set_visible(hits.contains(&i));
        }
        self.select(first);
        self.scroll.vadjustment().set_value(0.0);
        if !self.popup.is_visible() {
            // A new chat centers its composer. Fit above that anchor even
            // when the desktop has more room below the application window.
            if let Some(anchor) = self.popup.parent()
                && let Some(root) = anchor.ancestor(gtk::Window::static_type())
                && let Some(bounds) = anchor.compute_bounds(&root)
            {
                let room = (bounds.y() as i32 - 86).clamp(87, 319);
                // 23 px label, two 2 px insets and a 2 px gap.
                self.scroll.set_max_content_height((room / 29) * 29 - 2);
            }
            self.popup
                .set_pointing_to(Some(&gdk::Rectangle::new(0, 0, 410, 1)));
            self.popup.popup();
        }
    }
    fn choose(&self, index: usize, execute: bool) {
        let Some(q) = self.prompt.upgrade() else {
            return;
        };
        if !self.enabled.get() || !q.is_mapped() || !choices(&ui::content(&q)).contains(&index) {
            self.close();
            return;
        }
        let name = COMMANDS[index].0;
        self.close();
        if !execute && matches!(name, "/plan" | "/default" | "/goal" | "/review") {
            q.buffer().set_text(&format!("{name} "));
        } else {
            q.buffer().set_text(name);
        }
        q.buffer().place_cursor(&q.buffer().end_iter());
        self.close();
        q.grab_focus();
        if execute {
            emit(&self.tx, Event::RunCommand(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_command_prefix_shows_suggestions() {
        assert_eq!(choices("/").len(), COMMANDS.len());
        let names = |prefix| {
            choices(prefix)
                .into_iter()
                .map(|index| COMMANDS[index].0)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("/d"), ["/default", "/diff", "/dictate", "/drafts"]);
        assert_eq!(names("/dic"), ["/dictate"]);
        for (idx, (name, _)) in COMMANDS.iter().enumerate() {
            assert_eq!(choices(name).first(), Some(&idx));
            assert!(crate::commands::parse(name).is_some());
        }
        for text in [
            "/tmp",
            "/plan notes",
            "/plan/",
            "/.git",
            "/ż",
            "//",
            "//fork",
            "a /help",
            "/help\n",
        ] {
            assert!(choices(text).is_empty());
        }
    }
}
