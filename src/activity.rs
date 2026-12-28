//! Render the public parts of search and tool events as text. Never retain tool
//! arguments, embedded binary data, app state, resource payloads or metadata.
use crate::transcript::{
    inline::{open_link, web_host},
    items, string,
};
use gtk::{Orientation::Vertical as V, prelude::*};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Search,
    Mcp,
    Dynamic,
}

impl Kind {
    pub fn from(item: &Value) -> Option<Self> {
        match string(&item["type"]) {
            "webSearch" => Some(Self::Search),
            "mcpToolCall" => Some(Self::Mcp),
            "dynamicToolCall" => Some(Self::Dynamic),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Search => "WEB",
            Self::Mcp => "MCP",
            Self::Dynamic => "TOOL",
        }
    }
}

struct Link {
    host: String,
    title: String,
    address: String,
}

pub struct Detail {
    pub kind: Kind,
    links: Vec<Link>,
}

fn clean(s: &str, cap: usize) -> String {
    let mut chars = s.chars();
    let mut line: String = chars
        .by_ref()
        .take(cap)
        .map(|c| match c {
            '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            _ if c.is_control() && c != '\n' && c != '\t' => ' ',
            _ => c,
        })
        .collect();
    if chars.next().is_some() {
        line.push('…');
    }
    line.trim().to_owned()
}

fn short(s: &Value, cap: usize) -> String {
    clean(string(s), cap).replace(['\n', '\t'], " ")
}

pub fn progress(p: &Value) -> String {
    short(&p["message"], 240)
}

impl Detail {
    pub fn parse(kind: Kind, item: &Value, complete: bool) -> (Self, String, String) {
        let mut detail = Self {
            kind,
            links: Vec::new(),
        };
        let (heading, body) = if kind == Kind::Search {
            detail.search(item)
        } else {
            tool(kind, item, complete)
        };
        (detail, heading, body)
    }
    fn add_source(
        &mut self,
        url: &Value,
        title: &Value,
        note: &Value,
        description: &mut Vec<String>,
    ) {
        let uri = string(url);
        if self.links.len() >= 8
            || uri.len() > 2048
            || self.links.iter().any(|link| link.address == uri)
        {
            return;
        }
        let Some(host) = web_host(uri) else { return };
        let title = short(title, 140);
        let mut line = format!("{:02}   {}", self.links.len() + 1, host);
        if !title.is_empty() && title != host {
            line.push_str("   ·   ");
            line.push_str(&title)
        }
        let snippet = short(note, 196);
        if !snippet.is_empty() {
            line.push_str("\n     ");
            line.push_str(&snippet)
        }
        self.links.push(Link {
            host,
            title,
            address: uri.to_owned(),
        });
        description.push(line);
    }
    fn search(&mut self, item: &Value) -> (String, String) {
        let a = &item["action"];
        let mut queries = vec![];
        for q in [&item["query"], &a["query"]]
            .into_iter()
            .chain(items(&a["queries"]).iter().take(6))
        {
            let q = short(q, 320);
            if !q.is_empty() && !queries.contains(&q) {
                queries.push(q);
            }
        }
        let mut body = Vec::new();
        let heading = match string(&a["type"]) {
            "openPage" => "Open page".into(),
            "findInPage" => format!("Find on page  {}", short(&a["pattern"], 256)),
            _ if queries.is_empty() => "Search the web".into(),
            _ => format!("Search  {}", queries.join("\n        ")),
        };
        self.add_source(&a["url"], &Value::Null, &Value::Null, &mut body);
        // Results are an open schema. Accept only URLs in known positions.
        // Never render arbitrary markup, trigger a fetch or dump unknown fields.
        for result in items(&item["results"]).iter().take(32) {
            self.add_source(
                &result["url"],
                &result["title"],
                &result["snippet"],
                &mut body,
            );
            for nested in items(&result["entries"]).iter().take(8) {
                self.add_source(
                    &nested["url"],
                    &nested["title"],
                    &nested["snippet"],
                    &mut body,
                );
            }
            if self.links.len() == 8 {
                break;
            }
        }
        (heading, body.join("\n"))
    }

    pub fn release_links(&mut self) {
        self.links.clear()
    }

    pub fn sources(&self) -> Option<gtk::MenuButton> {
        if self.links.is_empty() {
            return None;
        }
        let list = gtk::Box::new(V, 3);
        let pop = gtk::Popover::new();
        pop.add_css_class("tool-sources");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(310)
            .max_content_height(226)
            .propagate_natural_height(true)
            .build();
        pop.set_child(Some(&scroll));
        for (index, link) in self.links.iter().enumerate() {
            let row = gtk::Box::new(V, 2);
            let host = crate::ui::short(&format!("{:02}   {}", index + 1, link.host));
            host.add_css_class("section");
            row.append(&host);
            if !link.title.is_empty() {
                let name = crate::ui::short(&link.title);
                name.add_css_class("minor");
                row.append(&name);
            }
            let button = gtk::Button::builder().child(&row).build();
            let popup = pop.downgrade();
            let (host, address) = (link.host.clone(), link.address.clone());
            button.connect_clicked(move |b| {
                let parent = b.root().and_downcast::<gtk::Window>();
                if let Some(p) = popup.upgrade() {
                    p.popdown();
                }
                if let Some(window) = parent {
                    open_link(&window, host.clone(), address.clone());
                }
            });
            list.append(&button);
        }
        let menu = gtk::MenuButton::builder()
            .label(format!("Sources  {}", self.links.len()))
            .popover(&pop)
            .build();
        menu.add_css_class("source-picker");
        menu.set_tooltip_text(Some("Review links before opening in a browser"));
        Some(menu)
    }
}

// Tool output is retained only for an explicit reveal inside its own card.
// Structured content is opaque. A JSON dump would expose headers and app state.
fn tool(kind: Kind, item: &Value, complete: bool) -> (String, String) {
    let mcp = kind == Kind::Mcp;
    let mut name = short(&item["tool"], 144);
    let namespace = short(
        if mcp {
            &item["server"]
        } else {
            &item["namespace"]
        },
        104,
    );
    if !namespace.is_empty() {
        name = format!("{namespace}   /   {name}");
    }
    if name.is_empty() {
        name = "Tool call".into();
    }
    let app = short(&item["appContext"]["appName"], 80);
    if mcp && !app.is_empty() && app != namespace {
        name = format!("{app}   ·   {name}");
    }
    if !complete {
        return (name, String::new());
    }
    let error = string(&item["error"]["message"]);
    if mcp && !error.is_empty() {
        return (name, clean(error, 1024));
    }
    let entries = if mcp {
        items(&item["result"]["content"])
    } else {
        items(&item["contentItems"])
    };
    let mut text = String::new();
    let mut other = 0;
    for e in entries.iter().take(32) {
        let expected = if mcp { "text" } else { "inputText" };
        if e["type"] == expected
            && let Some(s) = e["text"].as_str()
        {
            if text.len() >= 16 * 1024 {
                text.push_str("\n[… more text omitted …]");
                break;
            }
            let chunk = clean(s, 4096);
            if !chunk.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&chunk);
            }
        } else {
            other += 1
        }
    }
    if entries.len() > 32 {
        name.push_str("   ·   First 32 items");
    }
    if other > 0 || !item["result"]["structuredContent"].is_null() {
        name.push_str("   ·   Non-text data omitted");
    }
    (name, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_cards_keep_web_links_and_text_only() {
        let item = json!({"type":"webSearch","query":"orchids","action":{"type":"search","queries":["orchids","alpine orchid"]},
          "results":[{"entries":[{"url":"https://flower.test/a","title":"Alpine flora","snippet":"Cold meadows"},
                                 {"url":"https://flower.test/a","title":"duplicate"}]},
                     {"url":"https://flowers.test/x"},
                     {"url":"file:///tmp/hidden","title":"unsafe"},
                     {"url":"https://user@unsafe.test"},
                     {"url":"javascript:unsafe"},
                     {"url":"https://bad.test/\u{202e}unsafe"},
                     {"url":"mailto:x@unsafe.test"}]});
        let (detail, heading, body) = Detail::parse(Kind::Search, &item, true);
        assert_eq!(detail.links.len(), 2);
        assert_eq!(heading, "Search  orchids\n        alpine orchid");
        assert!(body.contains("flower.test") && body.contains("Cold meadows"));
        assert!(!body.contains("duplicate") && !body.contains("unsafe"));
    }

    #[test]
    fn page_search_retains_action_and_bounds_visible_sources() {
        let results = (0..60)
            .map(|i| json!({"url":format!("https://example.test/{i}")}))
            .collect::<Vec<_>>();
        let item = json!({"action":{"type":"findInPage","url":"https://books.test/?n=1","pattern":"Larch"},"results":results});
        let (detail, heading, body) = Detail::parse(Kind::Search, &item, true);
        assert_eq!(heading, "Find on page  Larch");
        assert_eq!(detail.links.len(), 8);
        assert_eq!(detail.links[0].address, "https://books.test/?n=1");
        assert!(body.contains("books.test") && !body.contains("?n=1"));
    }

    #[test]
    fn tools_keep_bounded_plain_text_without_private_fields() {
        let chunk = json!({"type":"inputText","text":"🍋".repeat(8192)});
        let item = json!({"type":"dynamicToolCall","tool":"demo","arguments":{"s":"ignored"},"contentItems":[
            {"type":"inputImage","imageUrl":"ignored"},{"type":"inputText","text":"A\u{0}B\u{202e}C"},chunk,chunk]});
        let (_, title, body) = Detail::parse(Kind::Dynamic, &item, true);
        assert!(!title.contains("ignored") && !body.contains("ignored"));
        assert!(body.starts_with("A B C") && body.contains("omitted"));
        assert!(body.len() < 17 * 1024);
    }
}
