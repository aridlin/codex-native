pub(crate) mod code;
pub(crate) mod inline;
mod jump;
#[path = "media.rs"]
mod media;
pub(crate) mod quote;
pub(crate) use media::thumbnail;
mod table;
use crate::{
    Event, Sender, emit,
    management::{self, Boundary},
    recall,
};
use gtk::{glib, prelude::*};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

// A response item ID need only be unique within its turn. Give each saved
// message an opaque stable name so loading older pages never shifts a target.
pub(crate) fn message_key(turn: &str, item: &str) -> Option<String> {
    if [turn, item]
        .iter()
        .any(|id| id.is_empty() || id.len() > 1024 || id.contains('\0'))
    {
        return None;
    }
    let data = format!("{turn}\0{item}");
    let hash = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, data.as_bytes())?;
    Some(format!("message-{hash}"))
}
pub(crate) fn row_key(row: &gtk::Widget) -> Option<String> {
    let key = row.widget_name();
    key.starts_with("message-").then(|| key.to_string())
}
pub fn title(v: &Value) -> String {
    let name = string(&v["name"]).trim();
    let text = if name.is_empty() {
        string(&v["preview"])
    } else {
        name
    };
    text.trim()
        .lines()
        .next()
        .unwrap_or("New chat")
        .chars()
        .take(110)
        .collect()
}

// The one-line running status is deliberately short. The expandable transcript
// keeps the exact command, including the shell and all arguments.
fn command_preview(raw: &str) -> &str {
    let mut command = raw.trim();
    if let Some((program, args)) = command.split_once(' ')
        && matches!(
            program.rsplit('/').next(),
            Some("zsh" | "bash" | "sh" | "fish")
        )
        && let Some(body) = args
            .strip_prefix("-lc ")
            .or_else(|| args.strip_prefix("-c "))
    {
        command = body;
        for delimiter in ['\'', '"'] {
            if let Some(quoted) = body
                .strip_prefix(delimiter)
                .and_then(|s| s.strip_suffix(delimiter))
            {
                command = quoted;
                break;
            }
        }
    }
    command.lines().next().unwrap_or_default()
}

pub fn activity(i: &Value) -> String {
    tool_label(i, true)
}

pub fn tool_label(i: &Value, live: bool) -> String {
    let text = match string(&i["type"]) {
        "commandExecution" => format!(
            "{}  {}",
            if live { "Running" } else { "Command" },
            command_preview(string(&i["command"]))
        ),
        "fileChange" => format!(
            "{}  {}",
            if live { "Updating" } else { "File" },
            items(&i["changes"])
                .iter()
                .map(|c| string(&c["path"]))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "mcpToolCall" => format!("{}  /  {}", string(&i["server"]), string(&i["tool"])),
        "dynamicToolCall" => format!(
            "{}  {}",
            if live { "Using" } else { "Tool" },
            string(&i["tool"])
        ),
        "webSearch" => format!(
            "{}  {}",
            if live { "Searching" } else { "Search" },
            string(&i["query"])
        ),
        "imageGeneration" => if live {
            "Generating image…"
        } else {
            "Image generation"
        }
        .to_owned(),
        "imageView" => if live {
            "Viewing image…"
        } else {
            "Image preview"
        }
        .to_owned(),
        _ => return String::new(),
    };
    let mut line: String = text.chars().take(72).collect();
    if line.len() < text.len() {
        line.push('…');
    }
    line.replace(['\n', '\r', '\0'], " ")
}

fn selectable(class: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .build();
    label.add_css_class(class);
    label
}

// Paint a compact paper cut with a small registration stripe at its right edge.
// The overlay measures its content, so long text reflows as the window resizes.
fn bubble(text: &str, files: &[String], edit: Option<gtk::Button>) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.add_css_class("user-content");
    if !files.is_empty() {
        let names = selectable("user-files");
        names.set_max_width_chars(66);
        names.set_text(&files.join("   ·   ").replace('\0', "�"));
        content.append(&names);
    }
    if !text.is_empty() {
        let prompt = selectable("user-body");
        quote::label(&prompt);
        prompt.set_max_width_chars(72);
        prompt.set_text(&text.replace('\0', "�"));
        content.append(&prompt);
    }
    let background = gtk::DrawingArea::new();
    background.set_can_target(false);
    background.set_draw_func(|area, c, width, height| {
        let highlighted = area.has_css_class("jump-target");
        let (w, h) = (width as f64, height as f64);
        c.set_antialias(gtk::cairo::Antialias::None);
        c.move_to(0.5, 0.5);
        c.line_to(w - 9., 0.5);
        c.line_to(w - 0.5, 9.);
        c.line_to(w - 0.5, h - 0.5);
        c.line_to(9., h - 0.5);
        c.line_to(0.5, h - 9.);
        c.close_path();
        c.set_source_rgb(0.063, 0.259, 0.157);
        let _ = c.fill_preserve();
        if highlighted {
            c.set_source_rgb(1., 0.824, 0.451);
            c.set_line_width(3.);
        } else {
            c.set_source_rgb(0.161, 0.471, 0.271);
            c.set_line_width(1.);
        }
        let _ = c.stroke();
        c.set_source_rgb(0.525, 0.933, 0.463);
        c.rectangle(w - 3., h - 15., 3., 15.);
        let _ = c.fill();
        for n in 0..6 {
            for j in 0..4 {
                if (n + j) % 2 == 0 {
                    c.rectangle(w - 12. - (n * 3) as f64, 1. + j as f64, 1., 1.);
                }
            }
        }
        let _ = c.fill();
    });
    let shell = gtk::Overlay::new();
    shell.set_child(Some(&background));
    shell.add_overlay(&content);
    shell.set_measure_overlay(&content, true);
    // Reuse the bubble's 32px leading inset. Never obscure selectable text
    // or change the height of the turn on pointer or keyboard focus.
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.set_halign(gtk::Align::End);
    row.add_css_class("user-row");
    if let Some(button) = edit {
        row.append(&button);
    } else {
        row.set_margin_start(32);
    }
    row.append(&shell);
    row
}

fn message_button(
    media: &media::Context,
    thread: Option<&str>,
    draft: Option<String>,
) -> Option<gtk::Button> {
    let tx = media.tx.as_ref()?.clone();
    let source = thread.filter(|id| crate::inbox::valid_id(id))?.to_owned();
    if media.cwd.is_none() || !crate::inbox::valid_id(&media.turn) {
        return None;
    }
    let turn = media.turn.clone();
    let (button, at) = if let Some(draft) = draft {
        let b = crate::icons::button("document-edit-symbolic");
        b.add_css_class("edit-prompt");
        b.set_valign(gtk::Align::Start);
        b.set_tooltip_text(Some("Edit in new chat"));
        b.update_property(&[gtk::accessible::Property::Label("Edit in new chat")]);
        (b, Boundary::Before { turn, draft })
    } else {
        let b = gtk::Button::with_label("Branch here");
        b.add_css_class("code-action");
        b.set_tooltip_text(Some("Start a new chat through the end of this turn"));
        (b, Boundary::Through(turn))
    };
    button.connect_clicked(move |_| management::branch_message(&tx, source.clone(), at.clone()));
    Some(button)
}

use crate::{
    tool_log::ToolGroup,
    turn_view::{Changes, Checklist},
};

#[derive(Debug, PartialEq)]
enum Block<'a> {
    Text(&'a str),
    Table(table::Table<'a>),
    Code(&'a str, &'a str),
}
fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    let mut opened: Option<(&str, &str)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let end = offset + line.len();
        if let Some((marker, language)) = opened {
            if trimmed.starts_with(marker) && trimmed.bytes().all(|c| c == marker.as_bytes()[0]) {
                result.push(Block::Code(language, &text[start..offset]));
                opened = None;
                start = end;
            }
        } else if let Some(c @ (b'`' | b'~')) = trimmed.bytes().next() {
            let width = trimmed.bytes().take_while(|b| *b == c).count();
            if width >= 3 {
                if offset > start {
                    table::split(&text[start..offset], &mut result);
                }
                let info = trimmed[width..].split_whitespace().next().unwrap_or("");
                opened = Some((&trimmed[..width], info));
                start = end;
            }
        }
        offset = end;
    }
    if let Some((_, language)) = opened {
        result.push(Block::Code(language, &text[start..]));
    } else if start < text.len() {
        table::split(&text[start..], &mut result);
    }
    result
}

/// Render a document using the same formatting as a finished reply, without
/// a working directory or a channel for local file, tool or Canvas actions.
/// Web links still use the standard destination confirmation dialog.
pub(crate) fn render_markdown(body: &gtk::Box, text: &str) -> bool {
    let parts = blocks(text);
    if parts.len() > 128 {
        return false;
    }
    let media = media::Context::default();
    for block in parts {
        match block {
            Block::Text(s) => media.prose(body, s),
            Block::Table(t) => t.append(body, &media),
            Block::Code(language, source) => code::append(body, language, source, None),
        }
    }
    true
}

fn canvas_button(tx: &Sender, language: &str, text: &str) -> gtk::Button {
    let button = gtk::Button::with_label("Canvas  ↗");
    button.add_css_class("code-action");
    button.set_tooltip_text(Some("Open in Canvas"));
    let (tx, language, text) = (tx.clone(), language.to_owned(), text.to_owned());
    button.connect_clicked(move |_| emit(&tx, Event::Canvas(language.clone(), text.clone())));
    button
}
#[derive(Default)]
struct Pending {
    text: RefCell<String>,
    scheduled: Cell<bool>,
    frozen: Cell<usize>,
    chunks: Cell<usize>,
}

// Don't repeatedly shape the entire reply. Freeze whole lines in a bounded
// number of temporary labels. The original, unmodified buffer still owns
// the full message for final Markdown rendering and all reply actions.
const CHUNK: usize = 2048;
const MAX_CHUNKS: usize = 128;

fn boundary(text: &str) -> Option<usize> {
    text.as_bytes()
        .get(CHUNK..)?
        .iter()
        .position(|&b| b == b'\n')
        .map(|i| i + CHUNK)
}

impl Pending {
    fn flush(&self, label: &gtk::Label) {
        let text = self.text.borrow();
        let mut tail = &text[self.frozen.get()..];
        while self.chunks.get() < MAX_CHUNKS
            && let Some(n) = boundary(tail)
        {
            let Some(body) = label.parent().and_downcast::<gtk::Box>() else {
                return;
            };
            if self.chunks.get() == 0 {
                body.set_spacing(0);
                body.add_css_class("live-reply");
            }
            let stable = selectable("reply");
            let lines = tail[..n].strip_suffix('\r').unwrap_or(&tail[..n]);
            stable.set_text(&lines.replace('\0', "�"));
            body.insert_child_after(&stable, label.prev_sibling().as_ref());
            self.frozen.set(self.frozen.get() + n + 1);
            self.chunks.set(self.chunks.get() + 1);
            tail = &tail[n + 1..];
        }
        label.set_text(&tail.replace('\0', "�"));
    }
}
struct Reply {
    body: gtk::Box,
    label: gtk::Label,
    pending: Rc<Pending>,
}
impl Reply {
    fn new(rows: &gtk::Box) -> Self {
        let label = selectable("reply");
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.append(&label);
        rows.append(&body);
        Self {
            label,
            body,
            pending: Rc::default(),
        }
    }
    fn delta(&self, s: &str) {
        self.pending.text.borrow_mut().push_str(s);
        if self.pending.scheduled.replace(true) {
            return;
        }
        // Coalesce all text deltas into one label update per frame. A pending
        // draw must never overwrite the final formatted reply or a new chat.
        let weak = Rc::downgrade(&self.pending);
        self.label.add_tick_callback(move |label, _| {
            if let Some(state) = weak.upgrade() {
                state.scheduled.set(false);
                state.flush(label);
            }
            glib::ControlFlow::Break
        });
    }
    fn complete(
        self,
        text: &str,
        media: &media::Context,
        plan: bool,
        actions: bool,
        thread: Option<&str>,
    ) {
        let final_text = if text.is_empty() {
            self.pending.text.borrow().clone()
        } else {
            text.to_owned()
        };
        let safe = final_text.replace('\0', "�");
        while let Some(node) = self.body.first_child() {
            self.body.remove(&node);
        }
        if self.pending.chunks.get() > 0 {
            self.body.set_spacing(6);
            self.body.remove_css_class("live-reply");
        }
        let mut has_code = false;
        for block in blocks(&safe) {
            match block {
                Block::Text(body) => media.prose(&self.body, body),
                Block::Table(table) => table.append(&self.body, media),
                Block::Code(language, source) => {
                    has_code = true;
                    code::append(&self.body, language, source, media.tx.as_ref());
                }
            }
        }
        if actions
            && !safe.trim().is_empty()
            && let Some(tx) = &media.tx
        {
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            bar.add_css_class("reply-actions");
            let copy = gtk::Button::with_label(if plan { "Copy plan" } else { "Copy reply" });
            copy.add_css_class("code-action");
            let raw = Rc::new(safe);
            let value = raw.clone();
            copy.connect_clicked(move |b| {
                b.clipboard().set_text(value.as_str());
                b.set_label("Copied");
                let weak = b.downgrade();
                glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                    if let Some(b) = weak.upgrade() {
                        b.set_label(if plan { "Copy plan" } else { "Copy reply" });
                    }
                });
            });
            bar.append(&copy);
            if plan || (!has_code && raw.len() >= 640) {
                bar.append(&canvas_button(tx, "markdown", &raw));
            }
            if let Some(branch) = message_button(media, thread, None) {
                bar.append(&branch);
            }
            if !plan && raw.len() <= quote::LIMIT {
                let button = gtk::Button::with_label("Quote");
                button.add_css_class("code-action");
                button.set_tooltip_text(Some("Append this reply to your draft. Select a passage and press Ctrl R to quote just that part."));
                let quoted = raw.clone();
                let send = tx.clone();
                button.connect_clicked(move |_| emit(&send, Event::Quote(quoted.as_ref().clone())));
                bar.append(&button);
            }
            if plan {
                let use_plan = gtk::Button::with_label("Use in new chat  ›");
                use_plan.set_tooltip_text(Some(
                    "Prepare a new draft in the same folder. Review permissions before sending.",
                ));
                use_plan.add_css_class("use-plan");
                let tx = tx.clone();
                let raw = raw.clone();
                use_plan.connect_clicked(move |_| emit(&tx, Event::UsePlan(raw.as_ref().clone())));
                bar.append(&use_plan);
            }
            if let Some(thread) = thread
                && let Some(key) = row_key(self.body.upcast_ref())
                && let Some(button) = media.bookmarks.button(tx, thread, key, &raw)
            {
                bar.append(&button);
            }
            self.body.append(&bar);
        }
    }
}

pub struct Transcript {
    phone: crate::companion::Messages,
    rows: gtk::Box,
    navigator: jump::Navigator,
    media: media::Context,
    thread: Option<String>,
    first_prompt: bool,
    live: HashMap<String, Reply>,
    tools: Option<ToolGroup>,
    commands: HashMap<String, ToolGroup>,
    delegation: crate::agents::Inline,
    checklist: Option<Checklist>,
    changes: Option<Changes>,
    last_changes: Option<Changes>,
}
impl Transcript {
    pub fn new(rows: gtk::Box, bookmarks: crate::bookmarks::Index) -> Self {
        thread_local! { static STYLED: Cell<bool> = const { Cell::new(false) }; }
        if !STYLED.with(|x| x.replace(true)) {
            let css = gtk::CssProvider::new();
            css.load_from_string(include_str!("transcript.css"));
            gtk::style_context_add_provider_for_display(
                &rows.display(),
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        rows.add_css_class("transcript");
        rows.set_spacing(8);
        rows.set_margin_top(8);
        rows.set_margin_bottom(8);
        rows.set_margin_start(6);
        rows.set_margin_end(28);
        let mut log = Self::page(rows);
        log.media.bookmarks = bookmarks;
        log
    }
    pub fn mark_reply(&self, row: &gtk::Widget) {
        self.navigator.mark(row)
    }
    fn page(rows: gtk::Box) -> Self {
        Self {
            phone: Default::default(),
            navigator: jump::Navigator::new(&rows),
            rows,
            media: media::Context::default(),
            thread: None,
            first_prompt: false,
            live: HashMap::new(),
            tools: None,
            commands: HashMap::new(),
            delegation: Default::default(),
            checklist: None,
            changes: None,
            last_changes: None,
        }
    }
    pub fn context(&mut self, cwd: Option<&str>, tx: &Sender) {
        self.media.cwd = cwd
            .filter(|p| std::path::Path::new(p).is_absolute())
            .map(Into::into);
        self.media.tx = Some(tx.clone());
    }
    pub fn bind_thread(&mut self, id: &Option<String>) {
        self.thread.clone_from(id);
    }
    pub fn turn(&mut self, turn: &str) {
        self.finish_turn();
        self.media.turn = turn.to_owned();
        self.first_prompt = true;
    }
    pub fn finish_turn(&mut self) {
        self.first_prompt = false;
        for group in self.commands.values() {
            group.finish();
        }
        self.commands.clear();
        self.tools = None;
        self.delegation = Default::default();
        self.checklist = None;
        if let Some(changes) = self.changes.take()
            && changes.available()
        {
            self.last_changes = Some(changes);
        }
    }
    pub fn plan_steps(&mut self, p: &Value) {
        if self.checklist.is_none() && items(&p["plan"]).is_empty() {
            return;
        }
        self.tools = None;
        self.checklist
            .get_or_insert_with(|| Checklist::new(&self.rows))
            .update(p);
    }
    fn change_row(&mut self) -> Option<&Changes> {
        let tx = self.media.tx.as_ref()?;
        Some(
            self.changes
                .get_or_insert_with(|| Changes::new(&self.rows, tx)),
        )
    }
    pub fn diff(&mut self, patch: &str) {
        if patch.is_empty() && self.changes.is_none() {
            return;
        }
        if let Some(c) = self.change_row() {
            c.update(patch);
        }
    }
    pub fn review(&self) -> Option<String> {
        self.changes
            .as_ref()
            .or(self.last_changes.as_ref())
            .and_then(Changes::patch)
    }
    fn command(&mut self, id: &str) -> ToolGroup {
        if let Some(owner) = self.commands.get(id) {
            return owner.clone();
        }
        let owner = self
            .tools
            .get_or_insert_with(|| ToolGroup::new(&self.rows))
            .clone();
        if !id.is_empty() {
            self.commands.insert(id.to_owned(), owner.clone());
        }
        owner
    }
    pub fn command_start(&mut self, i: &Value) {
        self.command(string(&i["id"])).start(i);
    }
    pub fn progress(&mut self, p: &Value) {
        if let Some(group) = self.commands.get(string(&p["itemId"])) {
            group.progress(p);
        }
    }
    pub fn command_output(&mut self, p: &Value) {
        self.command(string(&p["itemId"])).delta(p);
    }
    pub fn image(&self, token: u64, result: &Value) {
        self.media.image(token, result);
    }
    pub fn files(&self, window: &gtk::ApplicationWindow) {
        self.media.files(window);
    }
    pub fn attached(&self, paths: Vec<String>, pasted: Vec<String>) {
        self.media.attached(&self.rows, paths, pasted);
    }
    pub fn prepend(&mut self, turns: &[Value]) {
        let mut older = Self::page(gtk::Box::new(gtk::Orientation::Vertical, 0));
        older.media = self.media.older();
        older.thread.clone_from(&self.thread);
        for turn in turns.iter().rev() {
            older.turn(string(&turn["id"]));
            for i in items(&turn["items"]) {
                older.item(i);
            }
        }
        older.finish_turn();
        if self.last_changes.is_none() {
            self.last_changes = older.last_changes;
        }
        while let Some(row) = older.rows.last_child() {
            older.rows.remove(&row);
            self.rows.prepend(&row);
        }
    }
    pub(crate) fn phone_messages(&self) -> Value {
        self.phone.list()
    }
    pub(crate) fn phone_files(&self, seen: &Value) -> Value {
        self.media.phone_files(seen)
    }
    pub(crate) fn phone_download(&self, id: &str) -> Option<(String, Vec<u8>)> {
        self.media.phone_download(id)
    }
    pub fn reset(&mut self) {
        self.phone = Default::default();
        self.navigator.close();
        self.media.clear();
        self.thread = None;
        self.first_prompt = false;
        self.commands.clear();
        self.delegation = Default::default();
        self.checklist = None;
        self.changes = None;
        self.last_changes = None;
        self.live.clear();
        self.tools = None;
        while let Some(row) = self.rows.first_child() {
            self.rows.remove(&row);
        }
    }
    pub fn user(&mut self, s: &str) {
        self.prompt(s, &[], None);
    }
    pub fn user_with_files(&mut self, s: &str, files: &[String]) {
        let draft = (self.first_prompt && recall::editable(s)).then(|| s.to_owned());
        self.prompt(s, files, draft);
    }
    fn prompt(&mut self, s: &str, files: &[String], draft: Option<String>) {
        self.phone.user(s);
        self.first_prompt = false;
        self.tools = None;
        self.live.clear();
        let edit = draft
            .and_then(|draft| message_button(&self.media, self.thread.as_deref(), Some(draft)));
        let row = bubble(s, files, edit);
        if self.rows.last_child().is_some() {
            row.set_margin_top(6);
        }
        self.rows.append(&row);
    }
    pub fn delta(&mut self, id: &str, s: &str) {
        self.phone.reply(id, s, true);
        self.tools = None;
        self.live
            .entry(id.into())
            .or_insert_with(|| Reply::new(&self.rows))
            .delta(s);
    }
    pub fn item(&mut self, i: &Value) {
        match string(&i["type"]) {
            "userMessage" | "steeringUserMessage" => {
                let (text, files) = crate::attachments::history(&i["content"]);
                let draft = if self.first_prompt {
                    recall::edit_text(i)
                } else {
                    None
                };
                self.prompt(&text, &files, draft);
                if let Some(key) = message_key(&self.media.turn, string(&i["id"]))
                    && let Some(row) = self.rows.last_child()
                {
                    row.set_widget_name(&key);
                }
                self.media.history(&self.rows, i);
            }
            "imageGeneration" | "imageView" => {
                self.tools = None;
                self.media.generated(&self.rows, i);
            }
            "enteredReviewMode" => {
                self.tools = None;
                let label = selectable("review-entry");
                let target = string(&i["review"]).trim().replace('\0', "�");
                if target.is_empty() {
                    label.set_text("REVIEW");
                } else {
                    label.set_text(&format!("REVIEW   /   {target}"));
                }
                self.rows.append(&label);
            }
            "exitedReviewMode" => {
                self.tools = None;
                let review = string(&i["review"]);
                if !review.trim().is_empty() {
                    Reply::new(&self.rows).complete(
                        review,
                        &self.media,
                        false,
                        true,
                        self.thread.as_deref(),
                    );
                }
            }
            "agentMessage" | "plan" => {
                self.tools = None;
                let text = string(&i["text"]);
                self.phone.reply(string(&i["id"]), text, false);
                let proposal = i["type"] == "plan";
                let actions = proposal || i["phase"] != "commentary";
                let id = string(&i["id"]);
                if let Some(reply) = self
                    .live
                    .remove(id)
                    .or_else(|| (!text.is_empty()).then(|| Reply::new(&self.rows)))
                {
                    if let Some(key) = message_key(&self.media.turn, id) {
                        reply.body.set_widget_name(&key);
                    }
                    reply.complete(text, &self.media, proposal, actions, self.thread.as_deref());
                }
            }
            "commandExecution" | "webSearch" | "mcpToolCall" | "dynamicToolCall" => {
                self.command(string(&i["id"])).push(i)
            }
            "collabAgentToolCall" | "subAgentActivity" => {
                if let Some(tx) = &self.media.tx {
                    self.tools = None;
                    self.delegation.update(&self.rows, tx, i);
                }
            }
            _ if !activity(i).is_empty() => {
                self.tools
                    .get_or_insert_with(|| ToolGroup::new(&self.rows))
                    .push(i);
                if i["type"] == "fileChange"
                    && i["status"] == "completed"
                    && !items(&i["changes"]).is_empty()
                {
                    let cwd = self.media.cwd.clone();
                    if let Some(c) = self.change_row() {
                        c.file(&i["changes"], cwd.as_deref());
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn stable_chunks_split_on_complete_lines_only() {
        let mut text = "x".repeat(CHUNK - 1);
        text.push_str("żółć\r");
        assert_eq!(boundary(&text), None);
        text.push_str("\nŁódź\n");
        let p = boundary(&text).unwrap();
        assert_eq!(&text[p..], "\nŁódź\n");
        assert_eq!(boundary(&text[p + 1..]), None);
        assert_eq!(boundary(&"a".repeat(4 * CHUNK)), None);
    }
    #[test]
    fn fenced_blocks_preserve_whitespace_and_nested_delimiters() {
        let text = "intro\n````rust\n  let value = \"```\";\n```\n````\nafter";
        assert_eq!(
            blocks(text),
            vec![
                Block::Text("intro\n"),
                Block::Code("rust", "  let value = \"```\";\n```\n"),
                Block::Text("after")
            ]
        );
        assert_eq!(blocks("~~~py\n\tpass"), vec![Block::Code("py", "\tpass")]);
    }
    #[test]
    fn title_falls_back_to_first_line() {
        assert_eq!(
            title(&json!({"name":null,"preview":"first\nsecond"})),
            "first"
        );
    }
    #[test]
    fn shell_wrapper_is_hidden_in_running_status() {
        assert_eq!(
            command_preview("/usr/bin/zsh -lc 'cargo test'"),
            "cargo test"
        );
        assert_eq!(command_preview("cargo test"), "cargo test");
    }
}
