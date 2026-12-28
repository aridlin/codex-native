// Display projections only. A ChatGPT id is never submitted to the Codex RPCs.
use crate::transcript::{items, string, title};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Pinned,
    NeedsYou,
    Running,
    Drafts,
    Codex,
    ChatGpt,
}

#[derive(Default)]
pub struct Inbox {
    pub codex: Vec<Value>,
    pub pins: crate::pins::Pins,
    pub archived: bool,
    pub filter: Filter,
    pub scope: Option<crate::sections::Filter>,
    pub catalog: Vec<Value>,
    pub imported: HashMap<String, Value>,
    pub site: Vec<Value>,
    pub live: HashMap<String, Value>,
    pub query: String,
    pub limit: usize,
    pub extra: bool,
    pub catalog_error: String,
}
pub fn web(row: &Value) -> bool {
    row["product"] == "chatgpt"
}
// Keep the full server name for rename and search. Only the displayed
// sidebar label uses the shortened first line.
pub fn full_name(row: &Value) -> String {
    row["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| title(row))
        .replace('\0', "�")
}
pub fn valid_id(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub fn when(row: &Value) -> i64 {
    let n = row["updatedAt"].as_i64().unwrap_or_default();
    if n > 100_000_000_000 { n / 1000 } else { n }
}
impl Inbox {
    pub fn codex_rows(&self) -> impl Iterator<Item = &Value> {
        self.codex.iter().chain(
            self.pins
                .rows
                .values()
                .filter(|_| !self.archived && self.scope.is_none()),
        )
    }

    pub fn reset_page(&mut self, query: String) {
        self.limit = 40;
        self.query = query;
    }
    pub fn messages(&self, id: &str) -> &[Value] {
        self.live
            .get(id)
            .or_else(|| self.imported.get(id))
            .map(|r| items(&r["messages"]))
            .unwrap_or_default()
    }
    #[cfg(test)]
    pub fn merge(&mut self) -> Vec<Value> {
        let (rows, extra) = self.project(|_| true);
        self.extra = extra;
        rows
    }

    // Keep the original page for the task board and navigation. If filtering
    // would hide a match below that page, include it too. Both the base page
    // and the filtered page are bounded even for a large ChatGPT export.
    pub fn project(&self, matches: impl Fn(&Value) -> bool) -> (Vec<Value>, bool) {
        let query = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for r in self.codex_rows() {
            if self.scope.as_ref().is_some_and(|s| !s.includes(r)) {
                continue;
            }
            let id = string(&r["id"]);
            if !web(r) && valid_id(id) && seen.insert(id) {
                rows.push(json!({"product":"codex","id":id,"name":full_name(r),"updatedAt":when(r),"cwd":r["cwd"],"path":r["path"],"section":r["section"]}));
            }
        }
        if !self.archived && self.scope.is_none() {
            let mut known = HashMap::<&str, usize>::new();
            // Keep real timestamps ahead of undated entries. Never assign a fake
            // timestamp to a sidebar link that only has an ordering.
            for r in self
                .site
                .iter()
                .chain(self.imported.values())
                .chain(&self.catalog)
                .chain(self.live.values())
            {
                let id = string(&r["id"]);
                if !valid_id(id) {
                    continue;
                }
                if let Some(&i) = known.get(id) {
                    if when(r) >= when(&rows[i]) {
                        rows[i]["name"] = json!(title(r));
                        rows[i]["updatedAt"] = json!(when(r));
                    }
                } else {
                    known.insert(id, rows.len());
                    rows.push(
                        json!({"product":"chatgpt","id":id,"name":title(r),"updatedAt":when(r)}),
                    );
                }
            }
        }
        if !query.is_empty() {
            rows.retain(|row| string(&row["name"]).to_lowercase().contains(&query));
        }
        let mut visible = self.limit;
        if !self.archived {
            for row in &mut rows {
                if self.pins.contains(web(row), string(&row["id"])) {
                    row["pinned"] = Value::Bool(true);
                    visible = visible.saturating_add(1);
                }
            }
        }
        if self.scope.is_none() {
            rows.sort_by_key(|r| (r["pinned"] != true, std::cmp::Reverse(when(r))));
        }
        if self.filter == Filter::All {
            let extra = rows.len() > visible;
            rows.truncate(visible);
            return (rows, extra);
        }
        let mut selected = 0;
        let mut index = 0;
        rows.retain(|row| {
            let base = index < visible;
            index += 1;
            if selected > visible || !matches(row) {
                return base;
            }
            selected += 1;
            selected <= visible
        });
        (rows, selected > visible)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_includes_matches_beyond_first_page_without_hiding_board_data() {
        let mut b = Inbox {
            filter: Filter::ChatGpt,
            limit: 2,
            ..Default::default()
        };
        for i in 0..3 {
            b.codex
                .push(json!({"id":i.to_string(),"name":"Build","updatedAt":20-i}));
            b.catalog
                .push(json!({"id":i.to_string(),"name":"Travel","updatedAt":10-i}));
        }
        let (rows, extra) = b.project(web);
        assert!(extra);
        assert_eq!(rows.iter().filter(|r| web(r)).count(), 2);
        assert_eq!(rows.iter().filter(|r| !web(r)).count(), 2);
        let (rows, extra) = b.project(|r| !web(r) && r["id"] == "2");
        assert!(!extra);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["name"], "Build");
        b.query = "travel".into();
        let (rows, extra) = b.project(|r| !web(r));
        assert!(!extra);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(web));
        b.limit += 2;
        let (rows, extra) = b.project(web);
        assert!(!extra);
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn pins_precede_recent_rows_and_remain_searchable_beyond_normal_page() {
        let mut b = Inbox {
            limit: 1,
            codex: vec![
                json!({"id":"same","name":"Newest","updatedAt":300}),
                json!({"id":"second","name":"Second","updatedAt":200}),
            ],
            catalog: vec![json!({"id":"same","name":"Web pin","updatedAt":100})],
            ..Default::default()
        };
        b.pins.set(true, "same", true).unwrap();
        b.pins.set(false, "old", true).unwrap();
        b.pins.rows.insert(
            "old".into(),
            json!({"id":"old","name":"Older pin","updatedAt":50}),
        );
        let rows = b.merge();
        assert!(b.extra);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["name"], "Web pin");
        assert_eq!(rows[1]["name"], "Older pin");
        assert_eq!(rows[2]["name"], "Newest");
        assert!(rows[2]["pinned"].is_null());
        b.reset_page("OLDER".into());
        let found = b.merge();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "old");
        b.reset_page(String::new());
        b.codex
            .push(json!({"id":"old","name":"Fresh title","updatedAt":400}));
        let deduped = b.merge();
        assert_eq!(deduped.len(), 4);
        assert_eq!(deduped[0]["name"], "Fresh title");
        b.archived = true;
        b.codex.clear();
        assert!(b.merge().is_empty());
    }
    #[test]
    fn archive_view_scopes_codex_only_and_keeps_web_history() {
        let name = "a".repeat(115) + " tail";
        let mut b = Inbox {
            archived: true,
            limit: 40,
            codex: vec![
                json!({"id":"same","name":name,"cwd":"/tmp/folder","path":"/tmp/history.jsonl"}),
                json!({"id":"bad","product":"chatgpt"}),
            ],
            site: vec![json!({"id":"same", "name":"Web title"})],
            ..Default::default()
        };
        let rows = b.merge();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], name);
        assert_eq!(rows[0]["path"], "/tmp/history.jsonl");
        assert_eq!(rows[0]["cwd"], "/tmp/folder");
        assert!(!web(&rows[0]));
        b.reset_page("TAIL".into());
        assert_eq!(b.merge().len(), 1);
        b.archived = false;
        b.reset_page(String::new());
        assert_eq!(b.merge().len(), 2);
    }
    #[test]
    fn unified_history_scopes_equal_ids_and_never_puts_messages_in_sidebar() {
        let mut b = Inbox::default();
        b.reset_page(String::new());
        b.codex
            .push(json!({"id":"same","name":"Backend","updatedAt":200}));
        b.catalog
            .push(json!({"id":"same","name":"Newer","updatedAt":300}));
        b.imported.insert(
            "same".into(),
            json!({"id":"same","name":"Older","updatedAt":100,"messages":[{"text":"private"}]}),
        );
        b.site.push(json!({"id":"bad/../../","name":"Bad link"}));
        let v = b.merge();
        assert_eq!(v.len(), 2);
        assert!(web(&v[0]));
        assert!(!web(&v[1]));
        assert_eq!(title(&v[0]), "Newer");
        assert!(v[0].get("messages").is_none());
        assert_eq!(b.messages("same")[0]["text"], "private");
        b.reset_page("NEW".into());
        assert_eq!(b.merge().len(), 1);
    }
    #[test]
    fn merge_uses_updated_time_and_limits_visible_rows() {
        let mut b = Inbox {
            limit: 2,
            ..Default::default()
        };
        b.catalog = vec![
            json!({"id":"b","updatedAt":1700000001000i64}),
            json!({"id":"c","updatedAt":0}),
        ];
        b.codex = vec![json!({"id":"a","updatedAt":1700000002})];
        let r = b.merge();
        assert!(b.extra);
        assert_eq!(r[0]["id"], "a");
        assert_eq!(r[1]["id"], "b");
    }
}
