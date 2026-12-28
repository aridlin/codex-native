//! Installed summaries determine whether a plugin is available. The skills
//! registry is the authority for skill names and paths in this chat folder.
//! A projectless session can have plugin skills but no marketplace listing.
use super::catalog::{Group, Source, Tool, clean};
use crate::{items, string};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

const LIMIT: usize = 1024;

fn label(value: &Value, limit: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= limit && !s.chars().any(char::is_control))
}
fn summary(market: &Value, plugin: &Value) -> Option<Group> {
    let id = label(&plugin["id"], 512)?;
    let view = &plugin["interface"];
    let name = label(&view["displayName"], 256)
        .or_else(|| label(&plugin["name"], 256))
        .unwrap_or(id);
    let enabled = plugin["installed"] == true
        && plugin["enabled"] == true
        && plugin["disabledReason"].is_null()
        && (plugin["availability"].is_null() || plugin["availability"] == "AVAILABLE");
    let state = match string(&plugin["disabledReason"]) {
        "disabled_by_admin" => "Blocked by admin",
        "plan_not_eligible" => "Plan unavailable",
        "required_app_unavailable" => "App required",
        _ if enabled => "Enabled",
        _ => "Disabled",
    };
    let market =
        label(&market["interface"]["displayName"], 100).or_else(|| label(&market["name"], 100));
    let version = label(&plugin["localVersion"], 60).or_else(|| label(&plugin["version"], 60));
    let capabilities = items(&view["capabilities"])
        .iter()
        .filter_map(|s| label(s, 50))
        .take(8)
        .collect::<Vec<_>>()
        .join(", ");
    let mut details = [market, version].into_iter().flatten().collect::<Vec<_>>();
    if !capabilities.is_empty() {
        details.push(&capabilities)
    }
    let description = clean(&view["shortDescription"]);
    if !description.is_empty() {
        details.push(&description)
    }
    Some(Group {
        id: id.into(),
        name: name.into(),
        state,
        description: details.join("  ·  "),
        tools: vec![],
        enabled,
    })
}

pub(super) fn installed(groups: &mut Vec<Group>, result: &Value) -> bool {
    let Some(markets) = result["marketplaces"].as_array() else {
        return true;
    };
    let mut partial = !items(&result["marketplaceLoadErrors"]).is_empty();
    let mut ids = HashMap::<String, usize>::new();
    for market in markets {
        for p in items(&market["plugins"]) {
            if p["installed"] != true {
                continue;
            }
            let Some(group) = summary(market, p) else {
                partial = true;
                continue;
            };
            if let Some(&i) = ids.get(&group.id) {
                if !group.enabled {
                    groups[i] = group
                }
                continue;
            }
            if groups.len() >= LIMIT {
                return true;
            }
            ids.insert(group.id.clone(), groups.len());
            groups.push(group);
        }
    }
    partial
}

pub(super) fn skills(groups: &mut Vec<Group>, result: &Value, root: &str) -> bool {
    let Some(entries) = result["data"].as_array() else {
        return true;
    };
    let mut index: HashMap<_, _> = groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), i))
        .collect();
    let mut partial = false;
    for entry in entries {
        if !root.is_empty() && Path::new(string(&entry["cwd"])) != Path::new(root) {
            continue;
        }
        partial |= !items(&entry["errors"]).is_empty();
        for skill in items(&entry["skills"]) {
            let Some(id) = label(&skill["pluginId"], 512) else {
                continue;
            };
            if root.is_empty() && !matches!(string(&skill["scope"]), "user" | "system" | "admin") {
                continue;
            }
            let Some(name) = label(&skill["name"], 200) else {
                continue;
            };
            let Some(path) = label(&skill["path"], 4096).filter(|p| Path::new(p).is_absolute())
            else {
                continue;
            };
            let i = if let Some(&i) = index.get(id) {
                i
            } else {
                if groups.len() >= LIMIT {
                    partial = true;
                    continue;
                }
                let i = groups.len();
                let (name, source) = id.split_once('@').unwrap_or((id, ""));
                groups.push(Group {
                    id: id.into(),
                    name: name.into(),
                    description: source.into(),
                    state: "Skills only",
                    tools: vec![],
                    enabled: true,
                });
                index.insert(id.into(), i);
                i
            };
            let group = &mut groups[i];
            if group.tools.len() >= LIMIT {
                partial = true;
                continue;
            }
            let description = [
                &skill["interface"]["shortDescription"],
                &skill["shortDescription"],
                &skill["description"],
            ]
            .into_iter()
            .map(clean)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
            group.tools.push(Tool {
                name: name.into(),
                description,
                enabled: skill["enabled"] == true,
                source: Source::Skill(path.into()),
            })
        }
    }
    for g in groups {
        g.tools
            .sort_by_cached_key(|t| (!t.enabled, t.name.to_lowercase()));
    }
    partial
}

// Never interpolate descriptions, prompts, URLs or server paths into a draft.
pub(super) fn selection(group: &Group, index: Option<usize>) -> Option<(&str, &str)> {
    let skill = group.tools.get(index?)?;
    if !group.enabled || !skill.enabled {
        return None;
    }
    let Source::Skill(path) = &skill.source else {
        return None;
    };
    Some((&skill.name, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> Value {
        json!({"marketplaces":[{"name":"lab","plugins":[
            {"id":"press@lab","installed":true,"enabled":true,"localVersion":"1.0",
             "interface":{"displayName":"Press Kit","shortDescription":"Check the layout","defaultPrompt":["secret"]},
             "shareContext":{"shareUrl":"secret"},"source":{"path":"secret"}},
            {"id":"uninstalled@lab","installed":false,"enabled":true},
            {"id":"press@other","installed":true,"enabled":true,"availability":"DISABLED_BY_ADMIN"}
        ]}]})
    }
    fn skills_fixture() -> Value {
        json!({"data":[{"cwd":"/work","skills":[
            {"pluginId":"press@lab","name":"press:layout","path":"/layout/SKILL.md","scope":"user","enabled":true,"description":"Small screens"},
            {"pluginId":"press@lab","name":"press:old","path":"/old/SKILL.md","scope":"user","enabled":false},
            {"pluginId":"press@other","name":"press:layout","path":"/other/SKILL.md","scope":"repo","enabled":true},
            {"pluginId":null,"name":"local","path":"/local/SKILL.md","scope":"user","enabled":true},
            {"pluginId":"press@lab","name":"press:missing","path":"relative","scope":"user","enabled":true}
        ]}]})
    }
    #[test]
    fn exact_plugin_identity_controls_the_attachment() {
        let mut a = vec![];
        assert!(!installed(&mut a, &fixture()));
        assert!(!skills(&mut a, &skills_fixture(), "/work"));
        assert_eq!(a.len(), 2);
        assert!(a[0].matches("press@lab"));
        assert!(a[0].matches("layout"));
        assert_eq!(a[0].tools.len(), 2);
        assert!(a[0].tools[0].matches("small screens"));
        assert!(!format!("{a:?}").contains("secret"));
        assert_eq!(
            selection(&a[0], Some(0)),
            Some(("press:layout", "/layout/SKILL.md"))
        );
        assert!(selection(&a[0], Some(1)).is_none());
        assert!(selection(&a[1], Some(0)).is_none());
        assert!(selection(&a[0], None).is_none());
    }
    #[test]
    fn projectless_mode_accepts_global_plugin_skills_without_a_marketplace() {
        let mut a = vec![];
        assert!(!skills(&mut a, &skills_fixture(), "/elsewhere"));
        assert!(a.is_empty());
        assert!(!skills(&mut a, &skills_fixture(), ""));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].state, "Skills only");
        assert_eq!(
            selection(&a[0], Some(0)),
            Some(("press:layout", "/layout/SKILL.md"))
        );
    }
    #[test]
    fn duplicate_or_partial_marketplaces_do_not_reenable_a_disabled_plugin() {
        let mut v = fixture();
        v["marketplaces"]
            .as_array_mut()
            .unwrap()
            .push(json!({"plugins":[{"id":"press@lab","installed":true,"enabled":false}]}));
        v["marketplaceLoadErrors"] = json!([{"message":"secret"}]);
        let mut a = vec![];
        assert!(installed(&mut a, &v));
        assert_eq!(a.len(), 2);
        assert!(!a[0].enabled);
        assert!(!format!("{a:?}").contains("secret"));
    }
}
