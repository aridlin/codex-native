//! The server owns discovery and changes. Keep the exact selector and treat
//! duplicate paths as ambiguous, even if the labels happen to match.
use crate::{items, string};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};

fn label(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.trim().is_empty()
            && s.len() <= max
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    })
}

pub(super) fn blocked_plugins(result: &Value) -> HashSet<String> {
    items(&result["marketplaces"])
        .iter()
        .flat_map(|m| items(&m["plugins"]))
        .filter(|p| {
            p["installed"] != true
                || p["enabled"] != true
                || !p["disabledReason"].is_null()
                || (!p["availability"].is_null() && p["availability"] != "AVAILABLE")
        })
        .filter_map(|p| label(&p["id"], 512).map(str::to_owned))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Skill {
    pub name: String,
    pub path: String,
    pub scope: &'static str,
    pub plugin: String,
    pub description: String,
    pub enabled: bool,
    pub blocked: bool,
    pub dependencies: usize,
}

impl Skill {
    fn parse(s: &Value, root: &str, blocked: &HashSet<String>) -> Option<Self> {
        let name = label(&s["name"], 200)?;
        let path = label(&s["path"], 4096)?;
        let p = Path::new(path);
        if !p.is_absolute()
            || p.file_name()?.to_str()? != "SKILL.md"
            || p.components().any(|c| c == Component::ParentDir)
            || path.split('/').skip(1).any(|s| matches!(s, "" | "."))
        {
            return None;
        }
        let scope = match string(&s["scope"]) {
            "repo" if !root.is_empty() => "Project",
            "user" => "User",
            "system" => "System",
            "admin" => "Admin",
            _ => return None,
        };
        let plugin = if s["pluginId"].is_null() {
            ""
        } else {
            label(&s["pluginId"], 512)?
        };
        let description = [
            &s["description"],
            &s["interface"]["shortDescription"],
            &s["shortDescription"],
        ]
        .into_iter()
        .find_map(|v| v.as_str().filter(|t| !t.trim().is_empty()))
        .unwrap_or("")
        .chars()
        .take(2048)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
        Some(Self {
            name: name.into(),
            path: path.into(),
            scope,
            plugin: plugin.into(),
            description,
            enabled: s["enabled"].as_bool()?,
            blocked: blocked.contains(plugin),
            dependencies: items(&s["dependencies"]["tools"]).len(),
        })
    }
    pub fn matches(&self, q: &str, tab: u8) -> bool {
        if (tab == 1 && !self.enabled) || (tab == 2 && self.enabled) {
            return false;
        }
        if q.is_empty() {
            return true;
        }
        let text = format!(
            "{} {} {} {} {}",
            self.name, self.description, self.path, self.scope, self.plugin
        )
        .to_lowercase();
        q.split_whitespace().all(|s| text.contains(s))
    }
    pub fn change(&self) -> Option<Value> {
        (!self.blocked).then(|| json!({"path":self.path,"enabled":!self.enabled}))
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pub skills: Vec<Skill>,
    pub skipped: usize,
}
impl Catalog {
    pub fn parse(result: &Value, root: &str, blocked: &HashSet<String>) -> Option<Self> {
        let data = result["data"].as_array()?;
        let [entry] = data.as_slice() else {
            return None;
        };
        if !root.is_empty() && Path::new(string(&entry["cwd"])) != Path::new(root) {
            return None;
        }
        let rows = entry["skills"].as_array()?;
        let mut skipped = items(&entry["errors"]).len();
        let mut groups = HashMap::<&str, usize>::new();
        for row in rows {
            *groups.entry(string(&row["path"])).or_default() += 1;
        }
        let mut skills = Vec::new();
        for row in rows {
            if root.is_empty() && row["scope"] == "repo" {
                continue;
            }
            if groups[string(&row["path"])] != 1 || skills.len() >= 4096 {
                skipped += 1;
                continue;
            }
            if let Some(skill) = Skill::parse(row, root, blocked) {
                skills.push(skill)
            } else {
                skipped += 1;
            }
        }
        skills.sort_by_cached_key(|s| (s.name.to_lowercase(), s.scope, s.path.clone()));
        Some(Self { skills, skipped })
    }
    pub fn find(&self, path: &str) -> Option<usize> {
        self.skills.iter().position(|s| s.path == path)
    }
    pub fn current(&self, expected: &Skill) -> bool {
        self.find(&expected.path)
            .is_some_and(|i| self.skills[i] == *expected && !expected.blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(path: &str, scope: &str) -> Value {
        json!({"name":"report","path":path,"description":"Review print details","scope":scope,"enabled":true})
    }
    fn result(rows: Value) -> Value {
        json!({"data":[{"cwd":"/work","skills":rows}]})
    }
    #[test]
    fn exact_path_identifies_namesakes_and_global_scope_omits_repo_skills() {
        let mut local = row("/project/SKILL.md", "repo");
        local["enabled"] = json!(false);
        let value = result(json!([local, row("/profile/SKILL.md", "user")]));
        let blocked = HashSet::new();
        assert!(Catalog::parse(&value, "/elsewhere", &blocked).is_none());
        assert_eq!(
            Catalog::parse(&value, "", &blocked).unwrap().skills.len(),
            1
        );
        let c = Catalog::parse(&value, "/work", &blocked).unwrap();
        assert_eq!(c.skills.len(), 2);
        let s = &c.skills[c.find("/project/SKILL.md").unwrap()];
        assert!(s.matches("print project", 2) && !s.matches("report", 1));
        assert_eq!(
            s.change(),
            Some(json!({"path":"/project/SKILL.md","enabled":true}))
        );
        let mut changed = s.clone();
        assert!(c.current(&changed));
        changed.name = "another".into();
        assert!(!c.current(&changed));
    }
    #[test]
    fn malformed_ambiguous_or_unknown_selectors_cannot_be_used() {
        let v = result(json!([
            row("/d/SKILL.md", "user"),
            row("/d/SKILL.md", "admin"),
            row("relative/SKILL.md", "user"),
            row("/x/../y/SKILL.md", "repo"),
            row("/path/config.toml", "user"),
            row("/b/SKILL.md", "other"),
            row("/a/\n/SKILL.md", "system"),
            row("/a//SKILL.md", "user")
        ]));
        let c = Catalog::parse(&v, "/work", &HashSet::new()).unwrap();
        assert_eq!(c.skipped, 8);
        assert!(c.skills.is_empty());
    }
    #[test]
    fn explicit_plugin_restrictions_override_skill_flag() {
        let plugins = blocked_plugins(
            &json!({"marketplaces":[{"plugins":[{"id":"kit@press","enabled":true,"installed":true,"availability":"DISABLED_BY_ADMIN"}]}]}),
        );
        let mut skill = row("/a/SKILL.md", "user");
        skill["pluginId"] = json!("kit@press");
        let v = result(json!([skill]));
        let c = Catalog::parse(&v, "/work", &plugins).unwrap();
        let s = &c.skills[0];
        assert!(!c.current(s));
        assert!(s.change().is_none());
    }
}
