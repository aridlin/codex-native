//! MCP resource descriptions are inert data. No URI is opened locally or
//! handed to the browser. Only an explicit Read uses the original registration.
use super::{
    Action,
    catalog::{Group, Source, Tool, clean},
};
use crate::{
    Event, Sender, emit, icons, items,
    press::{self, Style},
    string, ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_LISTED: usize = 4096;
const MAX_TEXT: usize = 64 * 1024;
const MAX_PARTS: usize = 64;

pub(super) struct Resource {
    uri: String,
    environment: Option<String>,
    template: bool,
    meta: String,
}
impl std::fmt::Debug for Resource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resource")
            .field("template", &self.template)
            .finish_non_exhaustive()
    }
}
fn valid(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.len()<=limit && !s.chars().any(|c|c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn entry(v: &Value, template: bool, env: Option<&str>) -> Option<Tool> {
    let uri = string(&v[if template { "uriTemplate" } else { "uri" }]);
    if !valid(uri, 4096) {
        return None;
    }
    let name = clean(&v["name"]);
    let title = clean(&v["title"]);
    let mut description = clean(&v["description"]);
    if !name.is_empty() && !title.is_empty() && name != title && !uri.contains(&name) {
        description = if description.is_empty() {
            name.clone()
        } else {
            format!("{name}  ·  {description}")
        };
    }
    let label = if title.is_empty() { name } else { title };
    let mut detail = Vec::new();
    if let Some(mime) = v["mimeType"].as_str().filter(|s| valid(s, 128)) {
        detail.push(mime.to_owned());
    }
    if let Some(bytes) = v["size"].as_u64() {
        detail.push(format!("{bytes} bytes"));
    }
    Some(Tool {
        name: if label.is_empty() {
            "Untitled resource".into()
        } else {
            label.chars().take(256).collect()
        },
        description: description.chars().take(512).collect(),
        enabled: !template,
        source: Source::Resource(Resource {
            uri: uri.into(),
            template,
            environment: env.map(str::to_owned),
            meta: detail.join("  ·  "),
        }),
    })
}
impl Resource {
    fn display_uri(&self) -> String {
        // Queries can contain signed data. Exclude them from labels, search
        // and tooltips, and hide embedded authority credentials.
        let raw = &self.uri;
        let base = raw.split(['?', '#']).next().unwrap_or_default();
        let mut text = if let Some((scheme, rest)) = base.split_once("://")
            && let Some((_, tail)) = rest.split('/').next().unwrap_or_default().rsplit_once('@')
        {
            let path = rest.split_once('/').map_or("", |(_, p)| p);
            format!("{scheme}://…@{tail}/{path}")
        } else {
            base.into()
        };
        if base.len() != raw.len() {
            text.push('…');
        }
        text
    }
    pub fn matches(&self, q: &str) -> bool {
        self.display_uri().to_lowercase().contains(q)
            || self
                .environment
                .as_ref()
                .is_some_and(|e| e.to_lowercase().contains(q))
            || self.meta.to_lowercase().contains(q)
            || (self.template && "templates".contains(q))
    }
    pub fn action(&self, enabled: bool) -> &'static str {
        if self.template {
            "TEMPLATE"
        } else if enabled {
            "READ  ›"
        } else {
            "UNAVAILABLE"
        }
    }
    pub fn caption(&self) -> String {
        let uri = self.display_uri();
        if self.meta.is_empty() {
            uri
        } else {
            format!("{uri}  ·  {}", self.meta)
        }
    }
}

pub(super) fn append(groups: &mut Vec<Group>, rows: &[Value], attached: bool) -> bool {
    let mut left = MAX_LISTED.saturating_sub(groups.iter().map(|g| g.tools.len()).sum::<usize>());
    let mut partial = false;
    for row in rows {
        let id = string(&row["name"]);
        if !valid(id, 512) {
            partial = true;
            continue;
        }
        let environment = match &row["environmentId"] {
            Value::Null => None,
            Value::String(e) if valid(e, 512) => Some(e.as_str()),
            _ => {
                partial = true;
                continue;
            }
        };
        let mut entries = vec![];
        for (field, template) in [("resources", false), ("resourceTemplates", true)] {
            for v in items(&row[field]) {
                if left == 0 {
                    partial = true;
                    break;
                }
                if let Some(item) = entry(v, template, environment) {
                    entries.push(item);
                    left -= 1;
                } else {
                    partial = true;
                }
            }
        }
        let count = entries.iter().filter(|e| e.enabled).count();
        let templates = entries.len() - count;
        let (state, enabled) = match row
            .get("runtimeStatus")
            .filter(|v| !v.is_null())
            .map(string)
        {
            Some("connected") | None if environment.is_some() && !attached => {
                ("Open a chat", false)
            }
            None if row["authStatus"] == "notLoggedIn" => ("Sign-in needed", false),
            Some("connected") | None if count > 0 => ("Listed", true),
            Some("connected") | None if templates > 0 => ("Templates", false),
            Some("connected") | None => ("None listed", false),
            Some("authenticationRequired") => ("Sign-in needed", false),
            Some("disabled") => ("Disabled", false),
            _ => ("Unavailable", false),
        };
        let mut caption = Vec::new();
        if let Some(env) = environment {
            caption.push(env.to_owned());
        }
        caption.push(format!(
            "{count} resource{}",
            if count == 1 { "" } else { "s" }
        ));
        if templates > 0 {
            caption.push(format!(
                "{templates} template{}",
                if templates == 1 { "" } else { "s" }
            ));
        }
        groups.push(Group {
            id: id.into(),
            name: id.into(),
            enabled,
            state,
            description: caption.join("  ·  "),
            tools: entries,
        });
    }
    partial
}

// A name-only read can select the wrong connection if the server advertises
// multiple registrations and an entry has no environment identifier.
pub(super) fn finish(groups: &mut [Group]) {
    let mut counts = HashMap::<String, usize>::new();
    for g in groups.iter() {
        *counts.entry(g.id.clone()).or_default() += 1;
    }
    for g in groups {
        if counts[&g.id] > 1
            && g.tools
                .iter()
                .any(|t| matches!(&t.source,Source::Resource(r) if r.environment.is_none()))
        {
            g.enabled = false;
            g.state = "Ambiguous server";
        }
    }
}

pub(super) fn selection<'a>(
    g: &'a Group,
    i: usize,
    thread: Option<&str>,
) -> Option<(&'a Tool, &'a Resource, Value)> {
    let t = g.tools.get(i)?;
    let Source::Resource(r) = &t.source else {
        return None;
    };
    if !g.enabled || !t.enabled || r.template || (r.environment.is_some() && thread.is_none()) {
        return None;
    }
    let mut params = json!({"server":g.id,"uri":r.uri});
    if let Some(id) = thread {
        params["threadId"] = json!(id);
    }
    if let Some(env) = &r.environment {
        params["environmentId"] = json!(env);
    }
    Some((t, r, params))
}

fn text_preview(result: &Value, uri: &str) -> (String, &'static str) {
    let Some(parts) = result["contents"].as_array() else {
        return (
            String::new(),
            "Could not read the resource. Check the connection and try again.",
        );
    };
    let mut output = String::new();
    let mut skipped = false;
    let mut truncated = parts.len() > MAX_PARTS;
    'parts: for part in parts.iter().take(MAX_PARTS) {
        let Some(text) = part["text"]
            .as_str()
            .filter(|_| part["uri"] == uri && part["blob"].is_null())
        else {
            skipped = true;
            continue;
        };
        let separator = if output.is_empty() { "" } else { "\n\n" };
        for ch in separator.chars().chain(text.chars()) {
            if output.len() + ch.len_utf8() > MAX_TEXT {
                truncated = true;
                break 'parts;
            }
            output.push(if ch.is_control() && !matches!(ch, '\t' | '\n' | '\r') {
                '�'
            } else {
                ch
            });
        }
    }
    let message = if output.is_empty() {
        "No text for this URI. Binary data and other resources are hidden."
    } else if truncated {
        "Partial preview. Copy includes only the displayed text."
    } else if skipped {
        "Other resources and binary data were omitted."
    } else {
        "Read-only preview. Nothing was added to the chat."
    };
    (output, message)
}

pub(super) struct Preview {
    pub serial: u64,
    window: gtk::Window,
    uri: String,
    text: gtk::TextView,
    copy: gtk::Button,
    note: gtk::Label,
}
impl Drop for Preview {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
impl Preview {
    pub fn open(
        parent: &gtk::Window,
        tx: &Sender,
        serial: u64,
        g: &Group,
        t: &Tool,
        r: &Resource,
    ) -> Self {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .title("MCP resource")
            .modal(true)
            .destroy_with_parent(true)
            .default_width(650)
            .default_height(420)
            .build();
        let body = gtk::Box::new(V, 9);
        body.add_css_class("goal-editor");
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(30);
        let head = gtk::Box::new(H, 10);
        head.append(&ui::label("RESOURCE   /", "section"));
        let name = ui::short(&t.name);
        name.add_css_class("title");
        name.set_tooltip_text(Some(&t.name));
        head.append(&name);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);
        let caption = format!("{}  ·  {}", g.id, r.caption());
        let meta = ui::short(&caption);
        meta.set_tooltip_text(Some(&caption));
        meta.add_css_class("minor");
        body.append(&meta);
        let text = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .monospace(true)
            .left_margin(12)
            .right_margin(18)
            .top_margin(12)
            .bottom_margin(14)
            .build();
        text.buffer().set_enable_undo(false);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .vexpand(true)
            .min_content_height(128)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        scroll.add_css_class("goal-text");
        body.append(&scroll);
        let bar = gtk::Box::new(H, 10);
        let note = ui::short("Reading resource…");
        note.add_css_class("minor");
        note.add_css_class("catalog-note");
        bar.append(&note);
        let copy = gtk::Button::new();
        press::key(&copy, &ui::label("COPY TEXT", "action"), Style::Key);
        copy.set_sensitive(false);
        let buffer = text.buffer();
        let hint = note.downgrade();
        copy.connect_clicked(move |b| {
            let (start, end) = buffer.bounds();
            b.clipboard().set_text(&buffer.text(&start, &end, false));
            if let Some(hint) = hint.upgrade() {
                hint.set_text("Preview text copied.");
            }
        });
        bar.append(&copy);
        body.append(&bar);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = window.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(w) = w.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let t = tx.clone();
        window.connect_close_request(move |_| {
            emit(&t, Event::Tools(Action::Dismiss(serial)));
            glib::Propagation::Proceed
        });
        window.present();
        Self {
            serial,
            window,
            uri: r.uri.clone(),
            text,
            copy,
            note,
        }
    }
    pub fn complete(&self, result: &Value) {
        if !self.window.is_visible() {
            return;
        }
        let (body, note) = text_preview(result, &self.uri);
        self.text.buffer().set_text(&body);
        self.copy.set_sensitive(!body.is_empty());
        self.note.set_text(note);
        self.note.set_tooltip_text(Some(note));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> Value {
        json!({
            "name":"paper",
            "environmentId":"local",
            "httpUrl":"private endpoint",
            "tools":{"run":{"description":"private tool"}},
            "resources":[{
                "title":"Field guide","name":"guide","mimeType":"text/plain",
                "uri":"notes://user:private@paper/guide?signature=private#section",
                "_meta":{"routing":"private"}
            }],
            "resourceTemplates":[{"name":"Book","uriTemplate":"notes://paper/{book}"}],
        })
    }

    #[test]
    fn exact_environment_and_uri_are_sent_only_for_concrete_resources() {
        let mut groups = Vec::new();
        let data = server();
        assert!(!append(&mut groups, std::slice::from_ref(&data), true));
        let g = &groups[0];
        assert_eq!(g.tools.len(), 2);
        let (entry, r, p) = selection(g, 0, Some("t")).unwrap();
        assert!(entry.matches("guide") && entry.matches("text/plain"));
        assert!(!r.caption().contains("private"));
        assert!(!entry.matches("private"));
        assert!(!format!("{g:?}").contains("private"));
        assert_eq!(
            p,
            json!({"server":"paper","threadId":"t","environmentId":"local","uri":data["resources"][0]["uri"]})
        );
        assert!(selection(g, 0, None).is_none());
        assert!(selection(g, 1, Some("t")).is_none());
        assert!(selection(g, 2, Some("t")).is_none());
        assert!(
            g.reference(crate::tools::Kind::Resources, Some(0))
                .is_none()
        );
        assert!(g.reference(crate::tools::Kind::Mcp, Some(0)).is_none());
    }
    #[test]
    fn disabled_and_ambiguous_names_do_not_fall_back_to_another_server() {
        let mut rows = Vec::new();
        let mut local = server();
        local["environmentId"] = Value::Null;
        append(&mut rows, std::slice::from_ref(&local), true);
        assert!(selection(&rows[0], 0, None).is_some());
        append(&mut rows, &[server()], true);
        finish(&mut rows);
        assert!(selection(&rows[0], 0, Some("t")).is_none());
        assert!(selection(&rows[1], 0, Some("t")).is_some());
        let mut bad = server();
        bad["environmentId"] = json!("");
        assert!(append(&mut rows, &[bad], true));
        assert_eq!(rows.len(), 2);
        for state in [
            "starting",
            "failed",
            "disabled",
            "authenticationRequired",
            "unknown",
        ] {
            local["runtimeStatus"] = json!(state);
            let mut rows = Vec::new();
            append(&mut rows, std::slice::from_ref(&local), true);
            assert!(selection(&rows[0], 0, None).is_none());
        }
    }

    #[test]
    fn preview_is_plain_bounded_text_for_only_the_requested_uri() {
        let result = json!({"contents":[
            {"uri":"different","text":"private"},
            {"uri":"here","text":"<i>raw</i>\u{0}"},
            {"uri":"here","blob":"private"},
            {"uri":"here","text":"test","_meta":"private"}
        ]});
        let (body, note) = text_preview(&result, "here");
        assert_eq!(body, "<i>raw</i>�\n\ntest");
        assert!(note.contains("omitted"));
        let long = json!({"contents":[{"uri":"here","text":"猫".repeat(MAX_TEXT)}]});
        let (body, note) = text_preview(&long, "here");
        assert_eq!(body.len(), MAX_TEXT - MAX_TEXT % 3);
        assert!(note.contains("Partial"));
        assert!(text_preview(&result, "else").0.is_empty());
        assert!(
            !text_preview(&json!({"error":"private"}), "here")
                .1
                .contains("private")
        );
    }
}
