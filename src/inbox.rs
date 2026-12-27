// Display projections only. A ChatGPT id is never submitted to the Codex RPCs.
use crate::transcript::{items, string, title};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Inbox {
    pub codex: Vec<Value>,
    pub archived: bool,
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
    pub fn merge(&mut self) -> Vec<Value> {
        let query = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for r in &self.codex {
            let id = string(&r["id"]);
            if !web(r) && valid_id(id) && seen.insert(id) {
                rows.push(json!({"product":"codex","id":id,"name":full_name(r),"updatedAt":when(r),"cwd":r["cwd"],"path":r["path"]}));
            }
        }
        if !self.archived {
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
        rows.sort_by_key(|r| std::cmp::Reverse(when(r)));
        self.extra = rows.len() > self.limit;
        rows.truncate(self.limit);
        rows
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
