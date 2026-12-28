//! Live checklists and read-only views of patches reported by the app server.
use crate::{
    Event, Sender, emit, patch, press,
    transcript::{items, string},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    prelude::*,
};
use serde_json::Value;
use std::{cell::RefCell, fmt::Write, path::Path, rc::Rc};

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[derive(Default, Debug, PartialEq)]
pub(crate) struct Steps {
    rows: Vec<(&'static str, String)>,
    pub done: usize,
    pub current: String,
}
impl Steps {
    pub fn parse(list: &Value) -> Self {
        let mut steps = Self::default();
        for entry in items(list) {
            let text = clean(string(&entry["step"]).trim(), 2048);
            if text.trim().is_empty() {
                continue;
            }
            let status = match string(&entry["status"]) {
                "completed" => {
                    steps.done += 1;
                    "done"
                }
                "inProgress" => {
                    if steps.current.is_empty() {
                        steps.current.clone_from(&text);
                    }
                    "doing"
                }
                _ => "pending",
            };
            steps.rows.push((status, text));
        }
        if steps.current.is_empty() {
            steps.current = steps
                .rows
                .iter()
                .find(|r| r.0 != "done")
                .map(|r| r.1.clone())
                .unwrap_or_else(|| "All steps completed".into());
        }
        steps
    }
}
pub struct Checklist {
    widget: gtk::Expander,
    name: gtk::Label,
    ratio: gtk::Label,
    steps: gtk::Box,
    track: gtk::DrawingArea,
    progress: Rc<std::cell::Cell<(usize, usize)>>,
}
impl Checklist {
    pub fn new(rows: &gtk::Box) -> Self {
        let widget = gtk::Expander::new(None);
        widget.add_css_class("turn-steps");
        let title = gtk::Box::new(H, 10);
        let ratio = ui::label("", "section");
        let name = ui::short("");
        title.append(&ratio);
        title.append(&name);
        let track = gtk::DrawingArea::new();
        track.set_content_height(8);
        track.set_content_width(80);
        track.set_valign(gtk::Align::Center);
        let progress = Rc::new(std::cell::Cell::new((0usize, 0usize)));
        let p = progress.clone();
        track.set_draw_func(move |_, c, w, h| {
            let (done, n) = p.get();
            let filled = (w as usize * done / n.max(1)) as i32;
            c.set_antialias(gtk::cairo::Antialias::None);
            c.set_source_rgb(0.13, 0.42, 0.25);
            let _ = c.paint();
            c.set_source_rgb(0.53, 0.93, 0.46);
            for x in 0..filled {
                for y in 0..h {
                    if (x + y) % 5 != 0 {
                        c.rectangle(x as f64, y as f64, 1., 1.);
                    }
                }
            }
            let _ = c.fill();
        });
        title.append(&track);
        widget.set_label_widget(Some(&title));
        let steps = gtk::Box::new(V, 5);
        steps.set_margin_top(6);
        steps.set_margin_start(18);
        widget.set_child(Some(&steps));
        let shell = gtk::Box::new(V, 0);
        shell.append(&widget);
        rows.append(&press::plate(&shell, &widget, press::Style::Field));
        Self {
            widget,
            name,
            ratio,
            steps,
            track,
            progress,
        }
    }
    pub fn update(&self, params: &Value) {
        let s = Steps::parse(&params["plan"]);
        let count = s.rows.len();
        self.ratio
            .set_label(&format!("PLAN   {}/{}", s.done, count));
        self.progress.set((s.done, count));
        self.track.queue_draw();
        self.name.set_label(if count > 0 {
            &s.current
        } else {
            "No steps remaining"
        });
        self.widget
            .set_tooltip_text(Some("Show or hide the steps reported by Codex"));
        s.render(&self.steps, &clean(string(&params["explanation"]), 2048));
    }
}

impl Steps {
    pub fn count(&self) -> usize {
        self.rows.len()
    }
    pub fn render(&self, body_box: &gtk::Box, explanation: &str) {
        let count = self.count();
        while let Some(w) = body_box.first_child() {
            body_box.remove(&w);
        }

        if !explanation.trim().is_empty() {
            let note = ui::label(explanation, "minor");
            note.set_wrap(true);
            note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            body_box.append(&note);
        }
        for (index, (status, text)) in self.rows.iter().take(128).enumerate() {
            let row = gtk::Box::new(H, 9);
            let (mark, style) = match *status {
                "done" => ("✓", "section"),
                "doing" => ("▶", "section"),
                _ => ("·", "minor"),
            };
            let n = ui::label(&format!("{:02}  {mark}", index + 1), style);
            n.set_valign(gtk::Align::Start);
            row.append(&n);
            let body = ui::label(text, if *status == "doing" { "title" } else { "minor" });
            body.set_wrap(true);
            body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            body.set_selectable(true);
            body.set_hexpand(true);
            row.append(&body);
            body_box.append(&row);
        }
        if count > 128 {
            body_box.append(&ui::label("Showing the first 128 steps", "minor"));
        }
    }
}

// Older turns retain fileChange items but usually have no turn-level diff.
// Preserve patch order and repeated edits. Paths are labels, never opened.
fn name(raw: &str, cwd: Option<&Path>) -> String {
    let p = Path::new(raw);
    let rel = cwd.and_then(|base| p.strip_prefix(base).ok()).unwrap_or(p);
    let display = clean(&rel.to_string_lossy(), 4096);
    if display.trim().is_empty() {
        "file".into()
    } else {
        display
    }
}
fn append_changes(out: &mut String, changes: &Value, cwd: Option<&Path>) -> Result<(), ()> {
    for f in items(changes) {
        let Some(diff) = f["diff"].as_str() else {
            continue;
        };
        if out.len().saturating_add(diff.len()) > patch::MAX_BYTES {
            return Err(());
        }
        let from = name(string(&f["path"]), cwd);
        let kind = string(&f["kind"]["type"]);
        let renamed = f["kind"]["move_path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| name(s, cwd));
        let to = renamed.as_ref().unwrap_or(&from);
        let _ = writeln!(out, "diff --git a/{from} b/{to}");
        if renamed.is_some() {
            let _ = writeln!(out, "rename from {from}\nrename to {to}");
        }
        if matches!(kind, "add" | "delete") {
            let n = diff.lines().count();
            let sign = if kind == "add" {
                let _ = writeln!(out, "--- /dev/null\n+++ b/{to}\n@@ -0,0 +1,{n} @@");
                '+'
            } else {
                let _ = writeln!(out, "--- a/{from}\n+++ /dev/null\n@@ -1,{n} +0,0 @@");
                '-'
            };
            for line in diff.split_inclusive('\n') {
                out.push(sign);
                out.push_str(line);
                if out.len() > patch::MAX_BYTES {
                    return Err(());
                }
            }
            if !diff.is_empty() && !diff.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        } else {
            let _ = writeln!(out, "--- a/{from}\n+++ b/{to}");
            out.push_str(diff);
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
        if out.len() > patch::MAX_BYTES {
            return Err(());
        }
    }
    Ok(())
}
#[derive(Default)]
struct Content {
    saved: String,
    full: Option<String>,
    too_large: bool,
    added: usize,
    deleted: usize,
}
fn counts(diff: &str) -> (usize, usize) {
    let (mut added, mut deleted) = (0, 0);
    let mut body = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            body = false;
        } else if line.starts_with("@@") {
            body = true;
        } else if body {
            added += usize::from(line.starts_with('+'));
            deleted += usize::from(line.starts_with('-'));
        }
    }
    (added, deleted)
}
impl Content {
    fn raw(&self) -> &str {
        self.full.as_deref().unwrap_or(&self.saved)
    }
    fn message(&self) -> Option<String> {
        if self.too_large || self.raw().is_empty() {
            None
        } else {
            Some(self.raw().to_owned())
        }
    }
    fn replace(&mut self, raw: &str) {
        self.too_large = raw.len() > patch::MAX_BYTES;
        self.full = Some(if self.too_large {
            String::new()
        } else {
            raw.to_owned()
        });
        self.saved.clear();
        (self.added, self.deleted) = counts(self.raw());
    }
    fn append(&mut self, changes: &Value, cwd: Option<&Path>) {
        // History can include hundreds of edits. Only count the new sections.
        let start = self.saved.len();
        if append_changes(&mut self.saved, changes, cwd).is_err() {
            self.saved.clear();
            self.too_large = true;
            return;
        }
        let (add, del) = counts(&self.saved[start..]);
        self.added += add;
        self.deleted += del;
    }
}
#[derive(Clone)]
pub struct Changes {
    data: Rc<RefCell<Content>>,
    review: gtk::Button,
}
impl Changes {
    pub fn new(rows: &gtk::Box, tx: &Sender) -> Self {
        let review = gtk::Button::new();
        review.add_css_class("review-diff");
        let data = Rc::new(RefCell::new(Content::default()));
        let target = data.clone();
        let tx = tx.clone();
        review.connect_clicked(move |_| {
            if let Some(raw) = target.borrow().message() {
                emit(&tx, Event::Diff(raw));
            }
        });
        rows.append(&review);
        Self { data, review }
    }
    pub fn available(&self) -> bool {
        !self.data.borrow().raw().is_empty()
    }
    pub fn patch(&self) -> Option<String> {
        self.data.borrow().message()
    }
    pub fn update(&self, diff: &str) {
        self.data.borrow_mut().replace(diff);
        self.refresh();
    }
    pub fn file(&self, changes: &Value, cwd: Option<&Path>) {
        let mut data = self.data.borrow_mut();
        if data.full.is_some() || data.too_large {
            return;
        }
        data.append(changes, cwd);
        drop(data);
        self.refresh();
    }
    fn refresh(&self) {
        let d = self.data.borrow();
        self.review.set_visible(d.too_large || !d.raw().is_empty());
        self.review.set_sensitive(!d.too_large);
        if d.too_large {
            self.review
                .set_label("Changes exceed the 2 MiB review limit");
            return;
        }
        let (add, del) = (d.added, d.deleted);
        self.review
            .set_label(&format!("Review changes     +{add}   −{del}     ›"));
        self.review.set_tooltip_text(Some(if d.full.is_some() {
            "Open this turn’s unified diff"
        } else {
            "Inspect recorded patches in order. Counts include repeated edits."
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn plan_tracks_authoritative_state() {
        let s = Steps::parse(
            &json!([{"step":"A","status":"completed"},{"step":"B","status":"inProgress"},{"step":"C","status":"pending"}]),
        );
        assert_eq!((s.done, s.rows.len(), s.current.as_str()), (1, 3, "B"));
        assert_eq!(
            Steps::parse(&json!([{"step":"new","status":"pending"}])).done,
            0
        );
    }
    #[test]
    fn historical_edits_retain_relative_paths_and_payloads() {
        let mut out = String::new();
        append_changes(&mut out,&json!([
            {"path":"/box/a b","kind":{"type":"add"},"diff":"@@\n--- file\nabc"},
            {"path":"/box/c","kind":{"type":"delete"},"diff":"line\n"},
            {"path":"/box/c","kind":{"type":"update","move_path":"/box/d"},"diff":"@@ -1 +1 @@\n-a\n+b\n"}
        ]),Some(Path::new("/box"))).unwrap();
        assert!(out.contains("+++ b/a b\n@@ -0,0 +1,3 @@\n+@@\n+--- file\n+abc\n\\ No newline"));
        assert!(out.contains("--- a/c\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-line\n"));
        assert!(out.ends_with("rename to d\n--- a/c\n+++ b/d\n@@ -1 +1 @@\n-a\n+b\n"));
    }
    #[test]
    fn saved_counts_accumulate_until_the_net_diff_arrives() {
        let mut c = Content::default();
        for kind in ["add", "delete", "add"] {
            c.append(
                &json!([{"path":"sample","kind":{"type":kind},"diff":"a\nb\n"}]),
                None,
            );
        }
        assert_eq!((c.added, c.deleted), (4, 2));
        c.replace("--- a/sample\n+++ b/sample\n@@ -1 +1 @@\n---a\n+++b\n");
        assert_eq!((c.added, c.deleted), (1, 1));
        c.replace("");
        assert_eq!((c.added, c.deleted), (0, 0));
    }
    #[test]
    fn latest_server_snapshot_replaces_edits_including_when_undone() {
        let mut c = Content {
            saved: "before".into(),
            ..Default::default()
        };
        c.replace("after");
        assert_eq!(c.message().unwrap(), "after");
        c.replace("");
        assert!(c.message().is_none());
        c.replace(&"a".repeat(patch::MAX_BYTES + 1));
        assert!(c.too_large && c.message().is_none());
    }
}
