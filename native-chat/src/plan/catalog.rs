//! A model and its advertised effort options are one selection. Never infer
//! capabilities from a model name or from another account's Codex catalog.
use super::{Error, Value, field, json};
use std::collections::HashSet;

#[derive(Clone)]
pub struct Model {
    pub slug: String,
    pub name: String,
    pub efforts: Vec<Level>,
    pub default: Option<String>,
}
#[derive(Clone)]
pub struct Level {
    pub id: String,
    pub description: String,
}
impl Model {
    pub fn supports(&self, effort: &str) -> bool {
        self.efforts.iter().any(|e| e.id == effort)
    }
    fn parse(item: &Value) -> Option<Self> {
        if item["visibility"] != "list" {
            return None;
        }
        let slug = field(item, "slug").ok()?;
        let name = field(item, "display_name").ok()?;
        if slug.len() > 160 || name.len() > 160 {
            return None;
        }
        let mut ids = HashSet::new();
        let efforts: Vec<_> = item["supported_reasoning_levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = field(row, "effort").ok()?;
                if !super::id(id) || id.len() > 40 || !ids.insert(id) {
                    return None;
                }
                let description = field(row, "description")
                    .ok()
                    .filter(|s| s.len() <= 500)
                    .unwrap_or_default();
                Some(Level {
                    id: id.to_owned(),
                    description: description.to_owned(),
                })
            })
            .collect();
        let default = item["default_reasoning_level"]
            .as_str()
            .filter(|d| ids.contains(*d))
            .map(str::to_owned);
        Some(Self {
            slug: slug.into(),
            name: name.into(),
            efforts,
            default,
        })
    }
}
pub(super) fn list(data: &Value) -> Result<Vec<Model>, Error> {
    let mut seen = HashSet::new();
    let models: Vec<_> = data["models"]
        .as_array()
        .ok_or(Error::UnexpectedResponse)?
        .iter()
        .filter_map(Model::parse)
        .filter(|m| seen.insert(m.slug.clone()))
        .collect();
    if models.is_empty() {
        return Err(Error::UnexpectedResponse);
    }
    Ok(models)
}
pub(super) fn request(models: &[Model], slug: &str, effort: Option<&str>) -> Result<Value, Error> {
    let model = models
        .iter()
        .find(|m| m.slug == slug)
        .ok_or(Error::InvalidInput)?;
    let mut request = json!({"model":slug,"store":false,"stream":true});
    if let Some(level) = effort {
        if !model.supports(level) {
            return Err(Error::InvalidInput);
        }
        request["reasoning"] = json!({"effort":level});
    }
    Ok(request)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listed_levels_go_into_requests() {
        let catalog=list(&json!({"models":[
            {"visibility":"hide","slug":"hidden","display_name":"Hidden"},
            {"visibility":"list","slug":"one","display_name":"One","default_reasoning_level":"medium",
             "supported_reasoning_levels":[{"effort":"medium","description":"Balanced"},{"effort":"low"},{"effort":"medium"},{"effort":"bad id"},{"effort":null}]},
            {"visibility":"list","slug":"two","display_name":"Two","default_reasoning_level":"low"},
            {"visibility":"list","slug":"one","display_name":"Duplicate"}
        ]})).unwrap();
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].default.as_deref(), Some("medium"));
        assert_eq!(catalog[0].efforts.len(), 2);
        assert_eq!(catalog[0].efforts[0].description, "Balanced");
        assert!(catalog[1].default.is_none());
        assert_eq!(
            request(&catalog, "one", Some("low")).unwrap()["reasoning"],
            json!({"effort":"low"})
        );
        for model in ["one", "two"] {
            assert!(
                request(&catalog, model, None)
                    .unwrap()
                    .get("reasoning")
                    .is_none()
            );
        }
        for (slug, level) in [
            ("two", "low"),
            ("hidden", "medium"),
            ("one", "max"),
            ("one", "bad id"),
        ] {
            assert_eq!(
                request(&catalog, slug, Some(level)),
                Err(Error::InvalidInput)
            );
        }
    }
}
