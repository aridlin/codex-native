use crate::{Client, transcript::string};
use gtk::glib;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, os::unix::fs::DirBuilderExt, path::PathBuf};
fn path() -> PathBuf {
    glib::user_config_dir().join("codex-native/composer.json")
}
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Preferences {
    pub manual: bool,
    model: String,
    effort: BTreeMap<String, String>,
}
impl Preferences {
    pub fn load() -> Self {
        let data = fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        Self::parse(&data)
    }
    fn parse(data: &Value) -> Self {
        Self {
            manual: data["review"] == "user",
            model: string(&data["model"]).to_owned(),
            effort: serde_json::from_value(data["effort"].clone()).unwrap_or_default(),
        }
    }
    fn encode(&self) -> Value {
        json!({"model":self.model,"review":if self.manual{"user"}else{"auto_review"},"effort":self.effort})
    }
    fn save(&self) -> Result<(), String> {
        let file = path();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(file.parent().unwrap())
            .map_err(|e| e.to_string())?;
        glib::file_set_contents_full(
            file,
            self.encode().to_string().as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|e| e.to_string())
    }
    pub fn model_index(&self, models: &[Value]) -> u32 {
        models
            .iter()
            .position(|m| !self.model.is_empty() && m["model"] == self.model)
            .map_or(0, |i| i as u32 + 1)
    }
    pub fn effort_index(&self, model: &str, options: &[String]) -> u32 {
        self.effort
            .get(model)
            .and_then(|e| options.iter().position(|s| s == e))
            .map_or(0, |i| i as u32 + 1)
    }
    // GTK also emits selection notifications while rebuilding a menu. Compare
    // against what the saved choice displays in this catalog. A missing choice
    // temporarily displays the default (index zero) and should survive a save.
    fn remember(
        &mut self,
        models: &[Value],
        model_index: u32,
        efforts: &[String],
        effort_index: u32,
    ) -> bool {
        if model_index == 0 {
            if self.model_index(models) == 0 {
                return false;
            }
            self.model.clear();
            return true;
        }
        let Some(model) = models
            .get(model_index as usize - 1)
            .and_then(|m| m["model"].as_str())
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        let changed = self.model != model;
        if changed {
            self.model = model.to_owned();
        }
        if effort_index == self.effort_index(model, efforts) {
            return changed;
        }
        if effort_index == 0 {
            self.effort.remove(model);
        } else if let Some(effort) = efforts.get(effort_index as usize - 1) {
            self.effort.insert(model.to_owned(), effort.clone());
        } else {
            return changed;
        }
        true
    }

    // Each tab starts with a copy of the defaults. Write back only fields
    // the user changed here. A model edit in an older tab must not also
    // change the review policy for future tabs.
    fn update(
        &mut self,
        defaults: &mut Self,
        manual: bool,
        models: &[Value],
        model: u32,
        efforts: &[String],
        effort: u32,
    ) -> bool {
        let mut changed = false;
        if self.manual != manual {
            self.manual = manual;
            changed = defaults.manual != manual;
            defaults.manual = manual;
        }
        if self.remember(models, model, efforts, effort) {
            changed |= defaults.remember(models, model, efforts, effort);
        }
        changed
    }
}
impl Client {
    pub fn preferences_changed(&mut self) {
        let changed = self.active.composer.update(
            &mut self.prefs,
            self.ui.review.selected() == 1,
            &self.models,
            self.ui.model.selected(),
            &self.active.efforts,
            self.ui.effort.selected(),
        );
        if changed && let Err(e) = self.prefs.save() {
            self.ui
                .message(&format!("Composer preferences not saved · {e}"), true);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconnect_restores_each_tabs_ids_without_rewriting_defaults() {
        let mut defaults = Preferences::parse(&json!({"model":"a","effort":{"a":"high"}}));
        let mut first = defaults.clone();
        let mut second = defaults.clone();
        let models = [json!({"model":"a"}), json!({"model":"b"})];
        let levels = ["low".into(), "high".into()];
        assert!(second.update(&mut defaults, true, &models, 2, &levels, 1));
        let saved = defaults.clone();
        let reordered = [models[1].clone(), models[0].clone()];
        let reordered_levels = ["high".into(), "low".into()];
        assert_eq!(first.model_index(&reordered), 2);
        assert_eq!(first.effort_index("a", &reordered_levels), 1);
        assert_eq!(second.model_index(&reordered), 1);
        assert_eq!(second.effort_index("b", &reordered_levels), 2);
        assert!(!first.update(&mut defaults, false, &reordered, 2, &reordered_levels, 1));
        assert!(!first.update(&mut defaults, false, &reordered[..1], 0, &[], 0));
        assert_eq!(first.model_index(&reordered), 2);
        assert_eq!(defaults, saved);
        assert!(first.update(&mut defaults, false, &reordered, 2, &reordered_levels, 2));
        assert!(defaults.manual);
        assert_eq!(defaults.model_index(&reordered), 2);
        assert_eq!(defaults.effort_index("a", &reordered_levels), 2);
        assert_eq!(second.model_index(&reordered), 1);
    }
    #[test]
    fn temporary_fallback_preserves_choices_but_explicit_default_clears_them() {
        let mut prefs = Preferences::parse(&json!({"model":"b","effort":{"b":"high"}}));
        let models = [json!({"model":"a"}), json!({"model":"b"})];
        let efforts = ["medium".into(), "high".into()];
        assert!(!prefs.remember(&models[..1], 0, &[], 0));
        prefs.manual = true;
        let mut prefs = Preferences::parse(&prefs.encode());
        assert_eq!(prefs.model_index(&models), 2);
        assert!(!prefs.remember(&models, 2, &efforts[..1], 0));
        assert_eq!(prefs.effort_index("b", &efforts), 2);
        assert!(!prefs.remember(&models, u32::MAX, &efforts, u32::MAX));
        assert!(prefs.remember(&models, 2, &efforts, 0));
        assert_eq!(prefs.effort_index("b", &efforts), 0);
        assert!(prefs.remember(&models, 0, &[], 0));
        assert_eq!(prefs.model_index(&models), 0);
    }
    #[test]
    fn stable_ids_survive_reordering_and_missing_options() {
        let prefs = Preferences::parse(
            &json!({"model":"b","effort":{"a":"low","b":"high"},"review":"user"}),
        );
        assert_eq!(
            prefs.model_index(&[json!({"model":"b"}), json!({"model":"a"})]),
            1
        );
        assert_eq!(prefs.model_index(&[json!({"model":"a"})]), 0);
        let efforts = vec!["high".into(), "low".into()];
        assert_eq!(prefs.effort_index("a", &efforts), 2);
        assert_eq!(prefs.effort_index("b", &efforts), 1);
        assert_eq!(prefs.effort_index("b", &["medium".into()]), 0);
        assert!(prefs.manual);
        assert_eq!(Preferences::parse(&prefs.encode()), prefs);
    }
}
