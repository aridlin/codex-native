//! Inline file references and explicit local Codex skill inputs.
//! No file is read or authorized for browser upload by selecting a reference.
use crate::{
    Event, Sender,
    attachments::Attachments,
    emit,
    transcript::{items, string},
    ui,
};
use gtk::{gdk, glib, prelude::*};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    path::{Component, Path},
    rc::Rc,
    time::Duration,
};

const PAGE: usize = 6;
#[derive(Clone, PartialEq, Debug)]
pub struct Reference {
    pub root: String,
    path: String,
}
fn token(path: &str) -> String {
    if path
        .chars()
        .all(|c| c.is_alphanumeric() || "/_-.+".contains(c))
    {
        format!("@{path}")
    } else {
        format!("@{}", json!(path))
    }
}
fn contains(text: &str, needle: &str) -> bool {
    text.match_indices(needle).any(|(i, _)| {
        text[..i]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace)
            && text[i + needle.len()..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || ",;:!?)]}".contains(c))
    })
}
pub fn inline(parts: &[&str], piece: &Value) -> bool {
    let name = string(&piece["name"]);
    !name.is_empty() && parts.iter().any(|text| contains(text, &token(name)))
}
pub fn append(input: &mut Value, text: &str, refs: &[Reference]) {
    let Some(list) = input.as_array_mut() else {
        return;
    };
    for r in refs {
        if contains(text, &token(&r.path)) {
            list.push(
                json!({"type":"mention","name":r.path,"path":Path::new(&r.root).join(&r.path)}),
            );
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Query {
    start: i32,
    end: i32,
    skill: bool,
    search: String,
}
fn parse(before: &str, end: i32) -> Option<Query> {
    let segment = before.split_whitespace().next_back()?;
    if !before.ends_with(segment) || segment.len() > 220 {
        return None;
    }
    let skill = match segment.as_bytes().first()? {
        b'@' => false,
        b'$' => true,
        _ => return None,
    };
    let search = &segment[1..];
    if skill {
        if search.starts_with(|c: char| c.is_ascii_digit())
            || search
                .chars()
                .any(|c| !c.is_alphanumeric() && !"-_:. ".contains(c))
        {
            return None;
        }
    } else if search.starts_with('/') || search.contains("..") || search.contains(['@', '"']) {
        return None;
    }
    Some(Query {
        start: end - segment.chars().count() as i32,
        end,
        skill,
        search: search.into(),
    })
}
fn valid(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
}
#[derive(Clone)]
struct Choice {
    name: String,
    detail: String,
    path: String,
}
fn choices(q: &Query, root: &str, v: &Value) -> Vec<Choice> {
    let mut list = Vec::new();
    if q.skill {
        let term = q.search.to_lowercase();
        for row in items(&v["data"]) {
            if !root.is_empty() && Path::new(string(&row["cwd"])) != Path::new(root) {
                continue;
            }
            for s in items(&row["skills"]) {
                let name = string(&s["name"]);
                let path = string(&s["path"]);
                let scope = string(&s["scope"]);
                if s["enabled"] != true
                    || !valid(name, 200)
                    || !valid(path, 4096)
                    || (root.is_empty() && !matches!(scope, "system" | "admin" | "user"))
                {
                    continue;
                }
                let short = [
                    &s["interface"]["shortDescription"],
                    &s["shortDescription"],
                    &s["description"],
                ]
                .into_iter()
                .find_map(|s| s.as_str().filter(|s| !s.trim().is_empty()))
                .unwrap_or("");
                let blurb = short
                    .chars()
                    .take(240)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect::<String>();
                if !name.to_lowercase().contains(&term) && !blurb.to_lowercase().contains(&term) {
                    continue;
                }
                list.push(Choice {
                    name: name.into(),
                    detail: format!("{scope}  ·  {blurb}"),
                    path: path.into(),
                });
            }
        }
        list.sort_by_key(|s| {
            let name = s.name.to_lowercase();
            (!name.starts_with(&term), !name.contains(&term), name)
        });
    } else {
        for f in items(&v["files"]) {
            let path = string(&f["path"]);
            let folder = string(&f["match_type"]) == "directory";
            if root.is_empty()
                || string(&f["root"]) != root
                || !valid(path, 4096)
                || !Path::new(path)
                    .components()
                    .all(|p| matches!(p, Component::Normal(_)))
            {
                continue;
            }
            let name = string(&f["file_name"]);
            if !valid(name, 255) || (!folder && f["match_type"] != "file") {
                continue;
            }
            list.push(Choice {
                name: if folder {
                    format!("{name}/")
                } else {
                    name.into()
                },
                detail: path.into(),
                path: path.into(),
            });
        }
    }
    list.truncate(256);
    list
}

#[derive(Clone)]
pub struct Suggestions(Rc<State>);
struct State {
    tx: Sender,
    anchor: glib::WeakRef<gtk::TextView>,
    files: Attachments,
    enabled: Cell<bool>,
    root: RefCell<String>,
    generation: Cell<u64>,
    popup: gtk::Popover,
    title: gtk::Label,
    rows: Vec<(gtk::Button, gtk::Label, gtk::Label)>,
    pending: RefCell<Option<Query>>,
    selected: Cell<usize>,
    results: RefCell<Vec<Choice>>,
    skills: RefCell<Option<Value>>,
}
impl Drop for State {
    fn drop(&mut self) {
        if self.popup.parent().is_some() {
            self.popup.unparent();
        }
    }
}

impl Suggestions {
    pub fn new(
        prompt: &gtk::TextView,
        composer: &gtk::Box,
        files: &Attachments,
        tx: &Sender,
    ) -> Self {
        let popup = gtk::Popover::new();
        popup.set_autohide(false);
        popup.set_has_arrow(false);
        popup.set_focusable(false);
        popup.set_parent(composer);
        popup.set_position(gtk::PositionType::Top);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.add_css_class("slash-palette");
        body.add_css_class("suggestions");
        let title = ui::label("", "section");
        body.append(&title);
        let mut rows = Vec::new();
        for _ in 0..PAGE {
            let button = gtk::Button::new();
            button.set_focusable(false);
            button.set_focus_on_click(false);
            let line = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let name = ui::short("");
            name.add_css_class("section");
            let detail = ui::short("");
            detail.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            detail.add_css_class("minor");
            line.append(&name);
            line.append(&detail);
            button.set_child(Some(&line));
            body.append(&button);
            rows.push((button, name, detail));
        }
        popup.set_child(Some(&body));
        let state = Rc::new(State {
            tx: tx.clone(),
            anchor: prompt.downgrade(),
            files: files.clone(),
            enabled: Cell::new(false),
            root: RefCell::default(),
            generation: Cell::new(0),
            popup,
            title,
            rows,
            pending: RefCell::default(),
            selected: Cell::new(0),
            results: RefCell::default(),
            skills: RefCell::default(),
        });
        for (i, (b, _, _)) in state.rows.iter().enumerate() {
            let weak = Rc::downgrade(&state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.choose(s.selected.get() / PAGE * PAGE + i);
                }
            });
        }
        let weak = Rc::downgrade(&state);
        prompt.buffer().connect_changed(move |_| {
            if let Some(s) = weak.upgrade() {
                s.changed();
            }
        });
        let weak = Rc::downgrade(&state);
        prompt.buffer().connect_cursor_position_notify(move |b| {
            if let Some(s) = weak.upgrade()
                && s.pending
                    .borrow()
                    .as_ref()
                    .is_some_and(|q| q.end != b.cursor_position())
            {
                s.close();
            }
        });
        let weak = Rc::downgrade(&state);
        prompt.connect_has_focus_notify(move |t| {
            if !t.has_focus()
                && let Some(s) = weak.upgrade()
            {
                s.close();
            }
        });
        let weak = Rc::downgrade(&state);
        prompt.connect_unmap(move |_| {
            if let Some(s) = weak.upgrade() {
                s.close();
            }
        });
        Self(state)
    }
    pub fn reset(&self) {
        self.0.close();
        self.0.skills.take();
    }
    pub fn context(&self, enabled: bool, root: &str) {
        let s = &self.0;
        if s.enabled.replace(enabled) != enabled || *s.root.borrow() != root {
            self.reset();
            s.root.replace(root.into());
        }
    }
    pub fn query(&self, n: u64) -> Option<(&'static str, Value)> {
        let s = &self.0;
        let q = s.active(n)?;
        let root = s.root.borrow();
        if q.skill {
            let cwds = if root.is_empty() {
                vec![]
            } else {
                vec![root.as_str()]
            };
            Some(("skills/list", json!({"cwds":cwds,"forceReload":false})))
        } else if !root.is_empty() && !q.search.is_empty() {
            Some((
                "fuzzyFileSearch",
                json!({"query":q.search,"roots":[*root],"cancellationToken":format!("native-files-{}",s.tx.page)}),
            ))
        } else {
            None
        }
    }
    pub fn response(&self, n: u64, v: &Value) {
        let s = &self.0;
        let Some(q) = s.active(n) else { return };
        if !v["error"].is_null() {
            s.show("Unavailable on this server  ·  Esc to close");
            return;
        }
        if q.skill {
            s.skills.replace(Some(v["result"].clone()));
        }
        s.present(&q, &v["result"]);
    }
    pub fn handle(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let s = &self.0;
        if s.pending.borrow().is_none() {
            return false;
        }
        if key == gdk::Key::Escape {
            s.close();
            return true;
        }
        if mods.intersects(
            gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK,
        ) {
            return false;
        }
        let n = s.results.borrow().len();
        if !s.popup.is_visible() || n == 0 {
            // Pressing Enter during the debounce/request mustn't send a
            // partial filename or a literal skill prefix as a new task.
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab) {
                if s.popup.is_visible() && n == 0 {
                    s.close();
                } else {
                    s.show("Looking up suggestions…  ·  Esc to close");
                }
                return true;
            }
            return false;
        }
        let i = s.selected.get();
        match key {
            gdk::Key::Down | gdk::Key::Up => {
                s.selected
                    .set((i + if key == gdk::Key::Down { 1 } else { n - 1 }) % n);
                s.render();
            }
            gdk::Key::Tab | gdk::Key::Return | gdk::Key::KP_Enter => s.choose(i),
            _ => return false,
        }
        true
    }
}
impl State {
    fn current(&self) -> Option<Query> {
        let v = self.anchor.upgrade()?;
        if !self.enabled.get() || !v.is_mapped() || !v.has_focus() || !v.is_editable() {
            return None;
        }
        let b = v.buffer();
        if b.has_selection() {
            return None;
        }
        let end = b.cursor_position();
        let cursor = b.iter_at_offset(end);
        if !cursor.is_end() && !cursor.char().is_whitespace() {
            return None;
        }
        parse(
            &b.text(&b.iter_at_offset((end - 224).max(0)), &cursor, false),
            end,
        )
    }
    fn active(&self, n: u64) -> Option<Query> {
        if self.generation.get() != n {
            return None;
        }
        let q = self.current()?;
        self.pending
            .borrow()
            .as_ref()
            .filter(|saved| **saved == q)
            .cloned()
    }
    fn close(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.pending.take();
        self.results.take();
        if self.popup.is_visible() {
            self.popup.popdown();
        }
    }
    fn changed(self: &Rc<Self>) {
        let q = self.current();
        self.close();
        let Some(q) = q else {
            return;
        };
        let skill = q.skill;
        let empty = q.search.is_empty();
        self.pending.replace(Some(q));
        let n = self.generation.get();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(
            Duration::from_millis(if skill { 65 } else { 115 }),
            move || {
                let Some(s) = weak.upgrade() else { return };
                let Some(q) = s.active(n) else { return };
                if !skill && (empty || s.root.borrow().is_empty()) {
                    s.show(if s.root.borrow().is_empty() {
                        "Choose a project to search for files"
                    } else {
                        "Type a file name  ·  Ctrl Shift E to browse"
                    });
                } else if skill && let Some(v) = s.skills.borrow().as_ref() {
                    s.present(&q, v);
                } else {
                    emit(&s.tx, Event::Suggest(n));
                }
            },
        );
    }
    fn show(&self, title: &str) {
        self.title.set_text(title);
        if self.results.borrow().is_empty() {
            for (b, _, _) in &self.rows {
                b.set_visible(false);
            }
        }
        if !self.popup.is_visible() {
            let width = self
                .anchor
                .upgrade()
                .map_or(420, |p| p.width().clamp(314, 430));
            if let Some(child) = self.popup.child() {
                child.set_width_request(width);
            }
            self.popup
                .set_pointing_to(Some(&gdk::Rectangle::new(0, 0, width, 1)));
            self.popup.popup();
        }
    }
    fn present(&self, q: &Query, v: &Value) {
        self.selected.set(0);
        self.results.replace(choices(q, &self.root.borrow(), v));
        self.render();
    }
    fn render(&self) {
        let values = self.results.borrow();
        if values.is_empty() {
            self.show("No matches  ·  Esc to close");
            return;
        }
        let index = self.selected.get();
        let start = index / PAGE * PAGE;
        let skill = self.pending.borrow().as_ref().is_some_and(|q| q.skill);
        for (i, (button, name, detail)) in self.rows.iter().enumerate() {
            let Some(value) = values.get(start + i) else {
                button.set_visible(false);
                continue;
            };
            button.set_visible(true);
            let prefix = if skill { "$" } else { "@" };
            name.set_text(&format!("{prefix}{}", value.name));
            detail.set_text(&value.detail);
            detail.set_visible(skill || value.name.trim_end_matches('/') != value.detail);
            button.set_tooltip_text(Some(&value.path));
            if start + i == index {
                button.add_css_class("highlight");
            } else {
                button.remove_css_class("highlight");
            }
        }
        self.show(&format!(
            "{}   {}/{}     ↑ ↓    TAB    ESC",
            if skill { "SKILLS" } else { "FILES" },
            index + 1,
            values.len()
        ));
    }
    fn choose(&self, index: usize) {
        let Some(q) = self.active(self.generation.get()) else {
            self.close();
            return;
        };
        let Some(v) = self.anchor.upgrade() else {
            return;
        };
        let Some(value) = self.results.borrow().get(index).cloned() else {
            return;
        };
        let root = self.root.borrow().clone();
        self.close();
        let b = v.buffer();
        let insert = if q.skill {
            if !self.files.skill(&value.name, &value.path) {
                return;
            }
            String::new()
        } else {
            let result = token(&value.path);
            self.files.reference(Reference {
                root,
                path: value.path,
            });
            if q.end == b.char_count() {
                format!("{result} ")
            } else {
                result
            }
        };
        b.begin_user_action();
        b.delete(&mut b.iter_at_offset(q.start), &mut b.iter_at_offset(q.end));
        if !insert.is_empty() {
            b.insert_at_cursor(&insert);
        }
        b.end_user_action();
        self.close();
        v.grab_focus();
        v.scroll_mark_onscreen(&b.get_insert());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_is_unicode_and_email_and_prices_stay_literal() {
        let q = parse("a 🦊 @żółć", 9).unwrap();
        assert_eq!(
            (q.start, q.end, q.skill, q.search.as_str()),
            (4, 9, false, "żółć")
        );
        for text in [
            "me@example.net",
            "@pre ",
            "$22",
            "@../dir",
            "@/etc",
            "$$",
            "$(echo",
        ] {
            assert!(parse(text, 10).is_none());
        }
    }
    #[test]
    fn only_selected_and_unchanged_files_have_native_mentions() {
        let refs = vec![Reference {
            root: "/demo".into(),
            path: "src/żółć.rs".into(),
        }];
        let mut input = json!([]);
        append(&mut input, "see @src/żółć.rsx", &refs);
        assert!(items(&input).is_empty());
        append(&mut input, "see @src/żółć.rs now", &refs);
        assert_eq!(input[0]["path"], "/demo/src/żółć.rs");
        assert_eq!(token("a b.md"), "@\"a b.md\"");
    }
    #[test]
    fn constrain_file_results_and_explicit_skill_scope() {
        let files = json!({"files":[{"root":"/demo","path":"../other","file_name":"other","match_type":"file"},
            {"root":"/other","path":"file","file_name":"file","match_type":"file"},
            {"root":"/demo","path":"src/f.rs","file_name":"f.rs","match_type":"file"}]});
        assert_eq!(choices(&parse("@f", 2).unwrap(), "/demo", &files).len(), 1);
        let skills = json!({"data":[{"cwd":"/repo","skills":[
            {"name":"demo","scope":"user","enabled":true,"path":"/a"},
            {"name":"demo","scope":"user","enabled":false,"path":"/b"},
            {"name":"demo","scope":"repo","enabled":true,"path":"/c"}]}]});
        let q = parse("$demo", 5).unwrap();
        assert_eq!(choices(&q, "", &skills).len(), 1);
        assert_eq!(choices(&q, "/repo", &skills).len(), 2);
    }
}
