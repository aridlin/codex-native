//! Commands share a disclosure until another transcript row intervenes.
//! Keep strings, not GTK layouts, for folded groups. Search can read the
//! model directly and materialize just the page containing a match.
use crate::{
    activity::{Detail, Kind},
    transcript::{activity, items, string},
};
use gtk::{glib, prelude::*, subclass::prelude::*};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::Duration,
};

const COMMAND: usize = 32 * 1024;
const OUTPUT: usize = 64 * 1024;
const GROUP_OUTPUT: usize = 1024 * 1024;
const PAGE: usize = 10;

// Strip terminal styling, OSC hyperlinks/titles and control bytes. State
// survives split deltas. No escape is interpreted as markup or a terminal op.
#[derive(Default, Clone, Copy)]
enum Escape {
    #[default]
    Text,
    Esc,
    Csi,
    String,
    End,
}

#[derive(Default)]
struct Output {
    text: String,
    escape: Escape,
    cr: bool,
    clipped: bool,
}
impl Output {
    fn append(&mut self, s: &str) {
        use Escape::*;
        for c in s.chars() {
            let cr = std::mem::replace(&mut self.cr, c == '\r');
            if cr && c == '\n' {
                continue;
            }
            self.escape = match (self.escape, c) {
                (String | End, '\x07' | '\u{9c}') | (End, '\\') => Text,
                (String | End, '\x1b') => End,
                (String | End, _) => String,
                (_, '\x1b') => Esc,
                (Esc, '[') | (_, '\u{9b}') => Csi,
                (Esc, ']' | 'P' | '^' | '_') | (_, '\u{9d}') => String,
                (Esc, _) | (Csi, '@'..='~') => Text,
                (Csi, _) => Csi,
                (Text, _) => {
                    if c == '\r' {
                        self.text.push('\n');
                    } else if c == '\n' || c == '\t' || !c.is_control() {
                        self.text.push(c);
                    } else if c == '\0' {
                        self.text.push('�');
                    }
                    Text
                }
            };
            if self.text.len() > OUTPUT {
                // Leave headroom for the next burst, avoiding a memmove for
                // every single byte of a long-running process.
                let mut cut = OUTPUT / 8;
                while !self.text.is_char_boundary(cut) {
                    cut += 1;
                }
                self.text.drain(..cut);
                self.clipped = true;
            }
        }
    }
}

fn plain(text: &str) -> (String, bool) {
    let mut end = text.len().min(COMMAND);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let clipped = end < text.len();
    let mut body = text[..end].replace('\0', "�");
    if clipped {
        body.push_str(" … [truncated]");
    }
    (body, clipped)
}

#[derive(Default)]
struct Entry {
    command: bool,
    detail: Option<Detail>,
    revealed: bool,
    text: String,
    clipped: bool,
    output: Output,
    live: bool,
    failed: bool,
    status: String,
    revision: usize,
}

impl Entry {
    fn private(&self) -> bool {
        !self.live && self.detail.as_ref().is_some_and(|x| x.kind != Kind::Search)
    }
    fn body(&self) -> String {
        let mut text = self.text.clone();
        if self.output.clipped {
            text.push_str("\n[… earlier output omitted …]");
        }
        if !self.output.text.is_empty() && (!self.private() || self.revealed) {
            text.push('\n');
            text.push_str(&self.output.text);
        }
        text
    }
    fn complete(&mut self, item: &Value) {
        self.live = false;
        let exit = item["exitCode"].as_i64();
        let raw = string(&item["status"]);
        self.failed = matches!(raw, "failed" | "declined" | "cancelled" | "interrupted")
            || item["success"] == false
            || !item["error"].is_null()
            || exit.is_some_and(|x| x != 0);
        let status = match raw {
            "declined" | "cancelled" | "interrupted" => raw,
            _ if self.failed => "failed",
            _ => "completed",
        };
        if !self.command && self.detail.is_none() && self.failed {
            self.text = format!("[{status}]  {}", self.text);
        }
        self.status = status.to_uppercase();
        if let Some(code) = exit {
            self.status.push_str(&format!("  ·  exit {code}"));
        }
        if let Some(ms) = item["durationMs"].as_u64() {
            if ms < 1000 {
                self.status.push_str(&format!("  ·  {ms} ms"));
            } else {
                self.status
                    .push_str(&format!("  ·  {:.2} s", ms as f64 / 1000.));
            }
        }
        self.revision += 1;
    }
}

#[derive(Default)]
struct Activity {
    rows: Vec<Entry>,
    by_id: HashMap<String, usize>,
    counts: [usize; 4],
    failures: usize,
    running: usize,
    bytes: usize,
}

impl Activity {
    fn command(&mut self, id: &str) -> usize {
        self.started(id, 0)
    }
    fn started(&mut self, id: &str, kind: usize) -> usize {
        if let Some(&n) = self.by_id.get(id) {
            return n;
        }
        let n = self.rows.len();
        if !id.is_empty() {
            self.by_id.insert(id.into(), n);
        }
        self.counts[kind] += 1;
        self.running += 1;
        self.rows.push(Entry {
            command: kind == 0,
            live: true,
            status: "RUNNING".into(),
            ..Default::default()
        });
        n
    }
    fn output(&mut self, n: usize, s: &str, replace: bool) {
        let row = &mut self.rows[n];
        self.bytes -= row.output.text.len();
        if replace {
            row.output = Output::default();
        }
        row.output.append(s);
        row.revision += 1;
        self.bytes += row.output.text.len();
        if self.bytes > GROUP_OUTPUT {
            for (i, row) in self.rows.iter_mut().enumerate() {
                if i == n || row.output.text.is_empty() {
                    continue;
                }
                self.bytes -= row.output.text.len();
                row.output.text = String::new();
                if let Some(detail) = &mut row.detail {
                    detail.release_links()
                }
                row.output.clipped = true;
                row.revision += 1;
                if self.bytes <= GROUP_OUTPUT {
                    break;
                }
            }
        }
    }
    fn delta(&mut self, p: &Value) {
        let id = string(&p["itemId"]);
        let s = string(&p["delta"]);
        if id.is_empty() || s.is_empty() {
            return;
        }
        let n = self.command(id);
        if self.rows[n].live && self.rows[n].command {
            self.output(n, s, false);
        }
    }
    fn progress(&mut self, p: &Value) {
        let Some(&n) = self.by_id.get(string(&p["itemId"])) else {
            return;
        };
        let row = &self.rows[n];
        if row.live && row.detail.as_ref().is_some_and(|d| d.kind == Kind::Mcp) {
            let message = crate::activity::progress(p);
            if !message.is_empty() {
                self.output(n, &message, true);
            }
        }
    }
    fn detail(&mut self, kind: Kind, item: &Value, complete: bool) {
        let id = string(&item["id"]);
        if !complete && id.is_empty() {
            return;
        }
        let n = self.started(id, if kind == Kind::Search { 2 } else { 3 });
        let row = &mut self.rows[n];
        if !row.live || row.command || row.detail.as_ref().is_some_and(|d| d.kind != kind) {
            return;
        }
        let (detail, heading, body) = Detail::parse(kind, item, complete);
        row.detail = Some(detail);
        row.text = heading;
        row.revision += 1;
        if complete {
            self.running -= 1;
            row.complete(item);
            self.failures += usize::from(row.failed);
            self.output(n, &body, true);
        } else if !body.is_empty() {
            self.output(n, &body, true);
        }
    }
    fn start(&mut self, item: &Value, complete: bool) {
        if let Some(kind) = Kind::from(item) {
            return self.detail(kind, item, complete);
        }
        let n = self.command(string(&item["id"]));
        let row = &mut self.rows[n];
        if !row.live || !row.command {
            return;
        }
        if let Some(command) = item["command"].as_str() {
            (row.text, row.clipped) = plain(command);
            row.revision += 1;
        }
        if let Some(text) = item["aggregatedOutput"].as_str().filter(|s| !s.is_empty())
            && (complete || row.output.text.is_empty())
        {
            self.output(n, text, true);
        }
        if complete {
            self.running -= 1;
            self.rows[n].complete(item);
            self.failures += usize::from(self.rows[n].failed);
        }
    }
    fn push(&mut self, item: &Value) {
        let (kind, text) = match string(&item["type"]) {
            "commandExecution" | "webSearch" | "dynamicToolCall" | "mcpToolCall" => {
                return self.start(item, true);
            }
            "fileChange" => (
                1,
                items(&item["changes"])
                    .iter()
                    .map(|f| format!("{}  {}", string(&f["kind"]["type"]), string(&f["path"])))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => (3, activity(item)),
        };
        let mut row = Entry {
            text: plain(&text).0,
            ..Default::default()
        };
        row.complete(item);
        self.counts[kind] += 1;
        self.failures += usize::from(row.failed);
        self.rows.push(row);
    }
    fn finish(&mut self) {
        for row in self.rows.iter_mut().filter(|r| r.live) {
            row.live = false;
            row.failed = true;
            row.status = "STOPPED".into();
            row.revision += 1;
            self.failures += 1;
        }
        self.running = 0;
    }
    fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (n, (one, many)) in self.counts.into_iter().zip([
            ("command", "commands"),
            ("file update", "file updates"),
            ("search", "searches"),
            ("tool call", "tool calls"),
        ]) {
            if n > 0 {
                parts.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        }
        if self.running > 0 {
            parts.push(format!("{} running", self.running));
        }
        if self.failures > 0 {
            parts.push(format!("{} unsuccessful", self.failures));
        }
        parts.join("  ·  ")
    }
}

// The expander owns its model, including after Transcript advances to a new
// group. No per-window registry or strong backreference to a parent widget.
mod imp {
    use super::*;
    #[derive(Default)]
    pub struct Panel {
        pub(super) log: RefCell<Activity>,
        pub(super) cards: RefCell<Vec<Card>>,
        pub(super) first: Cell<usize>,
        pub(super) queued: Cell<bool>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Panel {
        const NAME: &'static str = "CodexToolPanel";
        type Type = super::Panel;
        type ParentType = gtk::Box;
    }
    impl ObjectImpl for Panel {}
    impl WidgetImpl for Panel {}
    impl BoxImpl for Panel {}
}
glib::wrapper! {
    pub struct Panel(ObjectSubclass<imp::Panel>) @extends gtk::Widget, gtk::Box,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}
struct Card {
    view: gtk::TextView,
    scroll: gtk::ScrolledWindow,
    status: gtk::Label,
    buttons: [gtk::Button; 2],
    extras: gtk::Box,
    reveal: gtk::Button,
    revision: usize,
}

// TextView only knows the height of wrapped lines after width allocation.
// Measure at idle to avoid reallocating the parent during GTK layout.
fn fit_wrapped(scroll: &gtk::ScrolledWindow, view: &gtk::TextView) {
    let (scroll, view) = (scroll.downgrade(), view.downgrade());
    glib::idle_add_local_once(move || {
        let (Some(scroll), Some(view)) = (scroll.upgrade(), view.upgrade()) else {
            return;
        };
        if view.width() <= 0 || !view.is_mapped() {
            return;
        }
        let buffer = view.buffer();
        let height = if buffer.line_count() >= 12 {
            222
        } else {
            let (top, line) = view.line_yrange(&buffer.end_iter());
            (top + line + view.top_margin() + view.bottom_margin() + 2).clamp(28, 222)
        };
        if scroll.min_content_height() != height {
            scroll.set_min_content_height(height);
        }
    });
}

fn copy(panel: &Panel, index: usize, output: bool) -> gtk::Button {
    let title = if output {
        "Copy output"
    } else {
        "Copy command"
    };
    let button = gtk::Button::with_label(title);
    button.add_css_class("code-action");
    let weak = panel.downgrade();
    button.connect_clicked(move |b| {
        let Some(panel) = weak.upgrade() else { return };
        let log = panel.imp().log.borrow();
        let row = &log.rows[index];
        let text = if output { &row.output.text } else { &row.text };
        if text.is_empty() || (!output && row.clipped) {
            return;
        }
        b.clipboard().set_text(text);
        b.set_label("Copied");
        let weak = b.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(1200), move || {
            if let Some(b) = weak.upgrade() {
                b.set_label(title);
            }
        });
    });
    button
}

impl Card {
    fn new(panel: &Panel, index: usize, row: &Entry) -> Self {
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("command-frame");
        let status = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.)
            .wrap(true)
            .build();
        status.add_css_class("command-state");
        let buttons = [copy(panel, index, false), copy(panel, index, true)];
        let extras = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let reveal = gtk::Button::new();
        if row.command || row.detail.is_some() {
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 3);
            bar.add_css_class("code-toolbar");
            bar.append(&status);
            if !row.command {
                reveal.add_css_class("code-action");
                reveal.set_tooltip_text(Some("Tool responses may contain private information"));
                let weak = panel.downgrade();
                reveal.connect_clicked(move |_| {
                    let Some(panel) = weak.upgrade() else { return };
                    {
                        let mut log = panel.imp().log.borrow_mut();
                        let row = &mut log.rows[index];
                        row.revealed = !row.revealed;
                        row.revision += 1;
                    }
                    panel.update();
                    if let Some(summary) = panel
                        .ancestor(gtk::Expander::static_type())
                        .and_downcast::<gtk::Expander>()
                        .and_then(|e| e.label_widget())
                    {
                        summary.notify("label");
                    }
                });
                bar.append(&extras);
                bar.append(&reveal);
            }
            for b in &buttons {
                bar.append(b);
            }
            frame.append(&bar);
        }
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .accepts_tab(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(10)
            .right_margin(8)
            .top_margin(5)
            .bottom_margin(5)
            .build();
        view.add_css_class("command-text");
        view.buffer().set_enable_undo(false);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(28)
            .max_content_height(222)
            .propagate_natural_height(true)
            .build();
        let (container, text) = (scroll.downgrade(), view.downgrade());
        scroll.hadjustment().connect_page_size_notify(move |_| {
            if let (Some(container), Some(text)) = (container.upgrade(), text.upgrade()) {
                fit_wrapped(&container, &text);
            }
        });
        let container = scroll.downgrade();
        view.connect_map(move |text| {
            if let Some(container) = container.upgrade() {
                fit_wrapped(&container, text);
            }
        });
        frame.append(&scroll);
        panel.append(&frame);
        Self {
            view,
            scroll,
            status,
            buttons,
            extras,
            reveal,
            revision: usize::MAX,
        }
    }
    fn update(&mut self, row: &Entry) {
        if row.revision == self.revision {
            return;
        }
        let adj = self.scroll.vadjustment();
        let follow =
            self.revision != usize::MAX && adj.upper() - adj.page_size() - adj.value() < 4.;
        self.revision = row.revision;
        self.status.set_text(&row.status);
        if let Some(detail) = &row.detail {
            self.status
                .set_text(&format!("{}   /   {}", detail.kind.label(), row.status));
            self.buttons[0].set_visible(false);
            self.buttons[1].set_visible(row.private() && row.revealed);
            self.reveal
                .set_visible(row.private() && !row.output.text.is_empty());
            self.reveal.set_label(if row.revealed {
                "Hide text"
            } else if row.failed {
                "Show error"
            } else {
                "Show text"
            });
            while let Some(w) = self.extras.first_child() {
                self.extras.remove(&w);
            }
            if !row.live
                && let Some(sources) = detail.sources()
            {
                self.extras.append(&sources);
            }
        }
        if row.failed {
            self.status.add_css_class("failed");
        }
        self.buttons[0].set_sensitive(!row.clipped && !row.text.is_empty());
        self.buttons[0].set_tooltip_text(
            row.clipped
                .then_some("Command truncated · copying disabled"),
        );
        self.buttons[1].set_sensitive(!row.output.text.is_empty());
        self.buttons[1].set_tooltip_text(row.output.clipped.then_some("Copy retained output only"));
        let b = self.view.buffer();
        let text = row.body();
        let (start, end) = b.bounds();
        let old = b.text(&start, &end, false);
        if let Some(extra) = text.strip_prefix(old.as_str()) {
            if !extra.is_empty() {
                b.insert(&mut b.end_iter(), extra);
            }
        } else {
            b.set_text(&text);
        }
        // A Find refresh can remount this scroller before GtkTextView has
        // measured its new last line. Reserve the unwrapped lines immediately.
        let rows = b.line_count().min(12);
        if self.scroll.min_content_height() < (rows * 18 + 12).min(222) {
            self.scroll
                .set_min_content_height((rows * 18 + 12).min(222));
        }
        if self.view.is_mapped() {
            fit_wrapped(&self.scroll, &self.view);
        }
        if follow && !b.has_selection() {
            self.view
                .scroll_to_iter(&mut b.end_iter(), 0., false, 0., 0.);
        }
    }
}

impl Panel {
    fn clear(&self) {
        while let Some(w) = self.first_child() {
            self.remove(&w);
        }
        self.imp().cards.borrow_mut().clear();
    }
    fn show_page(&self, first: usize) {
        self.clear();
        self.imp().first.set(first);
        let len = self.imp().log.borrow().rows.len();
        if len > PAGE {
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            let nav = |name, next| {
                let b = gtk::Button::with_label(name);
                b.add_css_class("code-action");
                let weak = self.downgrade();
                b.connect_clicked(move |_| {
                    if let Some(panel) = weak.upgrade() {
                        panel.show_page(next);
                    }
                });
                b
            };
            let earlier = nav("‹ Earlier", first.saturating_sub(PAGE));
            let later = nav("Later ›", first + PAGE);
            earlier.set_sensitive(first > 0);
            later.set_sensitive(first + PAGE < len);
            let text = gtk::Label::new(Some(&format!(
                "{}–{} of {len}",
                first + 1,
                (first + PAGE).min(len)
            )));
            text.set_hexpand(true);
            bar.append(&earlier);
            bar.append(&text);
            bar.append(&later);
            self.append(&bar);
        }
        self.update();
    }
    fn update(&self) {
        let state = self.imp();
        let log = state.log.borrow();
        let first = state.first.get();
        let mut cards = state.cards.borrow_mut();
        for (index, row) in log.rows.iter().enumerate().skip(first).take(PAGE) {
            if cards.len() <= index - first {
                cards.push(Card::new(self, index, row));
            }
            cards[index - first].update(row);
        }
    }
}

#[derive(Clone)]
pub struct ToolGroup {
    expander: gtk::Expander,
    summary: gtk::Label,
    panel: Panel,
}
impl ToolGroup {
    pub fn new(rows: &gtk::Box) -> Self {
        thread_local! { static STYLED: Cell<bool> = const {Cell::new(false)}; }
        if !STYLED.with(|x| x.replace(true)) {
            let css = gtk::CssProvider::new();
            css.load_from_string(include_str!("tool_log.css"));
            gtk::style_context_add_provider_for_display(
                &rows.display(),
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
            );
        }
        let summary = gtk::Label::builder().xalign(0.).wrap(true).build();
        summary.add_css_class("task-summary");
        let panel: Panel = glib::Object::new();
        panel.set_orientation(gtk::Orientation::Vertical);
        panel.set_spacing(4);
        let expander = gtk::Expander::new(None);
        expander.add_css_class("task-log");
        expander.set_label_widget(Some(&summary));
        expander.set_child(Some(&panel));
        // Move focus before GTK unparents the focused toolbar button. Doing
        // this in notify::expanded would be too late during a mouse fold.
        expander.connect_activate(|e| {
            if e.is_expanded() {
                e.grab_focus();
            }
        });
        let body = panel.clone();
        expander.connect_expanded_notify(move |e| {
            if e.is_expanded() {
                let n = body.imp().log.borrow().rows.len();
                body.show_page(n.saturating_sub(1) / PAGE * PAGE);
            } else {
                body.clear();
                // Re-expanding a group should never reveal previous private
                // tool output unless the user asks for it again.
                let mut changed = false;
                for row in &mut body.imp().log.borrow_mut().rows {
                    if row.revealed {
                        row.revealed = false;
                        row.revision += 1;
                        changed = true;
                    }
                }
                if changed && let Some(label) = e.label_widget() {
                    label.notify("label");
                }
            }
        });
        rows.append(&expander);
        Self {
            expander,
            summary,
            panel,
        }
    }
    pub fn start(&self, item: &Value) {
        if item["type"] != "commandExecution" && Kind::from(item).is_none() {
            return;
        }
        self.edit(|a| a.start(item, false));
    }
    pub fn delta(&self, p: &Value) {
        let mut log = self.panel.imp().log.borrow_mut();
        let old = log.rows.len();
        log.delta(p);
        let new_row = log.rows.len() != old;
        drop(log);
        if new_row {
            self.refresh(true);
            return;
        }
        self.schedule();
    }
    pub fn progress(&self, p: &Value) {
        self.panel.imp().log.borrow_mut().progress(p);
        self.schedule();
    }
    fn schedule(&self) {
        if self.panel.imp().queued.replace(true) {
            return;
        }
        let group = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(85), move || {
            group.panel.imp().queued.set(false);
            group.refresh(false);
        });
    }
    pub fn push(&self, item: &Value) {
        self.edit(|a| a.push(item));
    }
    pub fn finish(&self) {
        if self.panel.imp().log.borrow().running > 0 {
            self.edit(Activity::finish);
        }
    }
    fn edit(&self, f: impl FnOnce(&mut Activity)) {
        let mut log = self.panel.imp().log.borrow_mut();
        let n = log.rows.len();
        f(&mut log);
        let page_changed = n != log.rows.len() && log.rows.len() > PAGE;
        drop(log);
        self.refresh(page_changed);
    }
    fn refresh(&self, page_changed: bool) {
        let log = self.panel.imp().log.borrow();
        let text = log.summary();
        if self.summary.text().as_str() == text {
            // Search observes summary changes even while details are folded.
            self.summary.notify("label");
        } else {
            self.summary.set_text(&text);
        }
        if log.failures > 0 {
            self.summary.add_css_class("failed");
        }
        if log.running > 0 {
            self.summary.add_css_class("running");
        } else {
            self.summary.remove_css_class("running");
        }
        drop(log);
        if self.expander.is_expanded() {
            if page_changed {
                self.panel.show_page(self.panel.imp().first.get());
            } else {
                self.panel.update();
            }
        }
    }
}

pub fn visit(exp: &gtk::Expander, mut f: impl FnMut(usize, &str)) -> bool {
    let Some(panel) = exp.child().and_downcast::<Panel>() else {
        return false;
    };
    let log = panel.imp().log.borrow();
    for (i, row) in log.rows.iter().enumerate() {
        f(i, &row.body());
    }
    true
}

pub fn view(exp: &gtk::Expander, index: usize) -> Option<gtk::TextView> {
    let panel = exp.child().and_downcast::<Panel>()?;
    let first = index / PAGE * PAGE;
    if panel.imp().first.get() != first {
        panel.show_page(first);
    }
    panel
        .imp()
        .cards
        .borrow()
        .get(index - first)
        .map(|c| c.view.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_group_counts_failures_without_hiding_details() {
        let mut log = Activity::default();
        for status in ["completed", "failed"] {
            log.push(&json!({"type":"commandExecution","status":status,"command":"cargo test"}));
        }
        log.push(&json!({"type":"webSearch","query":"GTK"}));
        assert_eq!(log.summary(), "2 commands  ·  1 search  ·  1 unsuccessful");
        assert_eq!(log.rows[0].body(), "cargo test");
        assert_eq!(log.rows[1].status, "FAILED");
        assert_eq!(log.rows[1].body(), "cargo test");
        assert_eq!(log.rows[2].body(), "Search  GTK");
    }

    #[test]
    fn interleaved_mcp_progress_and_explicit_reveal() {
        let mut log = Activity::default();
        let start = json!({"id":"tools","type":"mcpToolCall","server":"calendar","tool":"agenda","arguments":{"value":"hidden-argument"}});
        log.start(&start, false);
        log.start(&start, false);
        log.start(
            &json!({"id":"b","type":"dynamicToolCall","tool":"render"}),
            false,
        );
        log.progress(&json!({"itemId":"b","message":"wrong kind"}));
        log.progress(&json!({"itemId":"tools","message":"Halfway\nthere"}));
        assert_eq!(log.rows[0].body(), "calendar   /   agenda\nHalfway there");
        assert_eq!(log.rows[1].body(), "render");
        let mut done = start;
        done["result"] = json!({"content":[{"type":"text","text":"Three meetings"},{"type":"image","data":"hidden-image"}],"_meta":{"foo":"hidden-meta"},"structuredContent":{"data":"hidden-body"}});
        done["durationMs"] = json!(370);
        log.push(&done);
        log.progress(&json!({"itemId":"tools","message":"late"}));
        log.push(&done);
        assert_eq!(log.summary(), "2 tool calls  ·  1 running");
        assert!(!log.rows[0].body().contains("Three meetings"));
        assert_eq!(log.rows[0].status, "COMPLETED  ·  370 ms");
        log.rows[0].revealed = true;
        assert!(log.rows[0].body().ends_with("Three meetings"));
        assert!(!log.rows[0].body().contains("hidden-"));
        log.push(&json!({"type":"dynamicToolCall","id":"b","tool":"render","success":false,"contentItems":[{"type":"inputText","text":"No data"}]}));
        assert_eq!(log.summary(), "2 tool calls  ·  1 unsuccessful");
        assert!(!log.rows[1].body().contains("No data"));
        log.rows[1].revealed = true;
        assert!(log.rows[1].body().ends_with("No data"));
    }

    #[test]
    fn interrupted_progress_and_failures_close_exactly_once() {
        let mut log = Activity::default();
        let started = json!({"type":"mcpToolCall","id":"tool","server":"notes","tool":"lookup"});
        log.start(&started, false);
        log.progress(&json!({"itemId":"tool","message":"Looking"}));
        log.push(&json!({"type":"mcpToolCall","tool":"index","server":"notes","error":{"message":"unavailable"}}));
        log.finish();
        log.push(&started);
        assert_eq!(log.summary(), "2 tool calls  ·  2 unsuccessful");
        assert!(!log.rows[1].body().contains("unavailable"));
        assert_eq!(log.rows[1].output.text, "unavailable");
        assert_eq!(log.rows[0].status, "STOPPED");
    }

    #[test]
    fn interleaved_events_and_late_deltas_do_not_duplicate_history() {
        let mut log = Activity::default();
        let a = json!({"type":"commandExecution","id":"a","command":"cargo check"});
        let b = json!({"type":"commandExecution","id":"b","command":"pwd"});
        log.delta(&json!({"itemId":"a","delta":"unfinished"}));
        log.start(&b, false);
        log.start(&a, false);
        assert_eq!(log.summary(), "2 commands  ·  2 running");
        log.delta(&json!({"itemId":"b","delta":"/tmp"}));
        log.push(&b);
        let done = json!({"type":"commandExecution","id":"a","exitCode":101,
            "durationMs":1250,"aggregatedOutput":"finished"});
        log.push(&done);
        log.push(&done);
        log.delta(&json!({"itemId":"a","delta":"late"}));
        assert_eq!(log.summary(), "2 commands  ·  1 unsuccessful");
        assert_eq!(log.rows[0].body(), "cargo check\nfinished");
        assert_eq!(log.rows[0].status, "FAILED  ·  exit 101  ·  1.25 s");
        assert_eq!(log.rows[1].body(), "pwd\n/tmp");
    }

    #[test]
    fn split_terminal_sequences_never_become_links_or_markup() {
        let mut output = Output::default();
        output.append("\x1b[3");
        output.append("2m<b>literal</b>\x1b[0m\r");
        output.append("\n\x1b]8;;https://example.test\x1b");
        output.append("\\link\x1b]8;;\x07\0");
        assert_eq!(output.text, "<b>literal</b>\nlink�");
    }

    #[test]
    fn tail_and_group_stay_bounded_at_unicode_boundaries() {
        let mut log = Activity::default();
        let text = "🍎".repeat(OUTPUT / 4 + 2);
        for id in 0..24 {
            log.delta(&json!({"itemId":id.to_string(),"delta":text}));
        }
        let held: usize = log.rows.iter().map(|r| r.output.text.len()).sum();
        assert_eq!(held, log.bytes);
        assert!(held <= GROUP_OUTPUT);
        assert!(log.rows[0].output.text.is_empty());
        assert!(
            log.rows
                .iter()
                .all(|r| r.output.clipped && r.output.text.len() <= OUTPUT)
        );
        assert!(log.rows.last().unwrap().output.text.ends_with('🍎'));
        log.finish();
        log.finish();
        assert_eq!(log.running, 0);
        assert_eq!(log.failures, 24);
    }
}
