//! A display-only projection. Don't retain MCP endpoint URLs, config, schemas,
//! provider metadata, credentials or raw startup errors in the browser.
use super::Kind;
use crate::{items, string};
use serde_json::Value;

#[derive(Debug)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    pub state: &'static str,
    pub description: String,
    pub tools: Vec<Tool>,
    pub enabled: bool,
}
#[derive(Debug)]
pub(super) enum Source {
    Tool,
    Skill(String),
    Resource(super::resources::Resource),
}
#[derive(Debug)]
pub(super) struct Tool {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub source: Source,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

pub(super) fn clean(v: &Value) -> String {
    string(v)
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .take(2048)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Tool {
    fn parse(name: &str, t: &Value) -> Option<Self> {
        if name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            name: name.to_string(),
            description: clean(&t["description"]),
            enabled: identifier(name) && t["isEnabled"].as_bool().unwrap_or(true),
            source: Source::Tool,
        })
    }
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || self.name.to_lowercase().contains(q)
            || self.description.to_lowercase().contains(q)
            || matches!(&self.source,Source::Resource(r) if r.matches(q))
    }
}
impl Group {
    pub fn parse(kind: Kind, v: &Value) -> Option<Self> {
        if kind == Kind::Apps {
            let id = string(&v["id"]);
            if !identifier(id) {
                return None;
            }
            let name = clean(&v["runtimeName"]);
            let enabled = v["enabled"] == true;
            let callable = v["callable"] == true;
            return Some(Self {
                id: id.to_string(),
                name: if name.is_empty() {
                    id.to_string()
                } else {
                    name
                },
                state: if !enabled {
                    "Disabled"
                } else if callable {
                    "Connected"
                } else {
                    "Unavailable"
                },
                description: String::new(),
                tools: vec![],
                enabled: enabled && callable,
            });
        }
        let id = string(&v["name"]);
        if id.is_empty() || id.chars().any(char::is_control) || id.len() > 512 {
            return None;
        }
        let mut tools: Vec<_> = v["tools"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, t)| Tool::parse(name, t))
            .collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        let auth = string(&v["authStatus"]);
        let (state, enabled) = match string(&v["runtimeStatus"]) {
            "disabled" => ("Disabled", false),
            "failed" => ("Connection failed", false),
            "cancelled" => ("Cancelled", false),
            "starting" => ("Starting", false),
            "notStarted" => ("Not started", false),
            "authenticationRequired" => ("Sign-in needed", false),
            _ if v["toolsError"].is_string() => ("Discovery failed", false),
            "connected" => ("Connected", true),
            _ if auth == "notLoggedIn" => ("Sign-in needed", false),
            "" if !tools.is_empty() => ("Tools listed", true),
            _ => ("Status unknown", false),
        };
        let mut details = vec![];
        if let Some(s) = v["environmentId"].as_str().filter(|s| identifier(s)) {
            details.push(s.to_string())
        }
        match auth {
            "oAuth" => details.push("OAuth".into()),
            "bearerToken" => details.push("Token authentication".into()),
            _ => {}
        }
        Some(Self {
            id: id.into(),
            name: id.into(),
            description: details.join("  ·  "),
            tools,
            state,
            enabled: enabled && identifier(id),
        })
    }
    pub fn enrich(&mut self, app: &Value) {
        if app["id"] != self.id {
            return;
        }
        let name = clean(&app["name"]);
        if !name.is_empty() {
            self.name = name
        }
        self.description = clean(&app["description"]);
        self.tools = items(&app["toolSummaries"])
            .iter()
            .filter_map(|t| Tool::parse(string(&t["name"]), t))
            .collect();
        self.tools.sort_by(|a, b| a.name.cmp(&b.name))
    }
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || self.name.to_lowercase().contains(q)
            || self.id.to_lowercase().contains(q)
            || self.description.to_lowercase().contains(q)
    }
    // Insert names only. A server-provided description must never turn into
    // instructions. App tags travel separately in the structured input.
    pub fn reference(&self, kind: Kind, index: Option<usize>) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let name = match index {
            Some(i) => Some(
                &self
                    .tools
                    .get(i)
                    .filter(|t| t.enabled && matches!(t.source, Source::Tool))?
                    .name,
            ),
            None => None,
        };
        match kind {
            Kind::Plugins | Kind::Resources => None,
            Kind::Mcp => Some(format!("`mcp__{}__{}`", self.id, name?)),
            Kind::Apps => {
                let label = if self.name.len() <= 80
                    && self
                        .name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " _-.".contains(c))
                {
                    &self.name
                } else {
                    &self.id
                };
                Some(match name {
                    Some(t) => format!("@{label} `{t}`"),
                    None => format!("@{label}"),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_a_selected_name_can_enter_the_composer() {
        let mut v = json!({"name":"paper","tools":{"read":{"description":"never insert this"},"a b":{}},"httpUrl":"private","toolListMeta":"private"});
        let g = Group::parse(Kind::Mcp, &v).unwrap();
        assert!(!format!("{g:?}").contains("private"));
        assert!(g.tools[1].matches("insert"));
        assert_eq!(
            g.reference(Kind::Mcp, Some(1)).as_deref(),
            Some("`mcp__paper__read`")
        );
        assert!(g.reference(Kind::Mcp, Some(0)).is_none());
        for status in ["failed", "authenticationRequired", "disabled", "mystery"] {
            v["runtimeStatus"] = json!(status);
            assert!(
                Group::parse(Kind::Mcp, &v)
                    .unwrap()
                    .reference(Kind::Mcp, Some(1))
                    .is_none()
            );
        }
    }
    #[test]
    fn availability_comes_from_the_installed_snapshot() {
        let mut app = json!({"id":"paper-demo","enabled":true,"callable":false});
        let meta = json!({"id":"paper-demo","name":"Paper","toolSummaries":[{"name":"search"},{"name":"write","isEnabled":false}]});
        let mut g = Group::parse(Kind::Apps, &app).unwrap();
        g.enrich(&meta);
        assert!(g.reference(Kind::Apps, None).is_none());
        app["callable"] = json!(true);
        let mut g = Group::parse(Kind::Apps, &app).unwrap();
        g.enrich(&meta);
        assert_eq!(
            g.reference(Kind::Apps, Some(0)).as_deref(),
            Some("@Paper `search`")
        );
        assert!(g.reference(Kind::Apps, Some(1)).is_none());
        assert_eq!(g.reference(Kind::Apps, None).as_deref(), Some("@Paper"));
    }
}
