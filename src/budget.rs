// Plan quota is account-wide. Only thread/tokenUsage/updated is attributable
// to this conversation. the cap starts when enabled.
use crate::inbox::valid_id;
use gtk::glib;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

pub const REACHED: &str = "Token limit reached · change it in Chat budgets.";

pub struct Settings {
    pub mode: u32,
    pub display: u32,
}

fn prefs() -> PathBuf {
    glib::user_config_dir().join("codex-native/budget.json")
}
fn state(id: &str) -> Option<PathBuf> {
    valid_id(id).then(|| {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("codex-native/budgets")
            .join(format!("{id}.json"))
    })
}
fn write(file: &Path, v: Value) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(file.parent().unwrap())
        .map_err(|e| e.to_string())?;
    glib::file_set_contents_full(
        file,
        v.to_string().as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )
    .map_err(|e| e.to_string())
}
fn read(file: &Path) -> Value {
    fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
impl Settings {
    fn parse(v: &Value) -> Self {
        Self {
            mode: v["mode"].as_u64().filter(|n| *n <= 2).unwrap_or(0) as u32,
            // Older versions had separate single- and dual-window choices.
            display: match v["display"].as_u64() {
                Some(1 | 2) => 1,
                Some(3 | 4) => 2,
                _ => 0,
            },
        }
    }
    pub fn load() -> Self {
        Self::parse(&read(&prefs()))
    }
    pub fn save(&self) -> Result<(), String> {
        // Preserve the on-disk short-window code for older clients.
        let display = if self.display == 2 { 3 } else { self.display };
        write(&prefs(), json!({"mode":self.mode,"display":display}))
    }
    pub fn handoff(&self) -> Option<(u64, &'static str)> {
        match self.mode {
            1 => Some((
                60,
                "This chat has reached its configured usage limit. Stop starting new work. Leave any in-progress changes in a safe state, briefly summarize what is done and what remains, then stop now. You have at most 60 seconds.",
            )),
            2 => Some((
                20,
                "This chat has reached its configured usage limit. Finish only the single step already in progress if it can safely finish within 20 seconds. Start no other work. Give a brief status and stop immediately.",
            )),
            _ => None,
        }
    }
}

pub struct Budget {
    pub limit: Option<u64>,
    pub reserve: Option<crate::usage::Reserve>,
    pub used: u64,
    total: Option<u64>,
}
impl Budget {
    pub fn draft() -> Self {
        Self {
            limit: None,
            reserve: None,
            used: 0,
            total: Some(0),
        }
    }
    pub fn open(id: &str) -> Self {
        Self::parse(&state(id).map(|p| read(&p)).unwrap_or_default())
    }
    fn parse(v: &Value) -> Self {
        let limit = v["limit"]
            .as_u64()
            .filter(|n| (1..=100_000_000).contains(n));
        Self {
            limit,
            reserve: crate::usage::Reserve::parse(&v["reserve"]),
            used: if limit.is_some() {
                v["used"].as_u64().unwrap_or_default()
            } else {
                0
            },
            total: v["total"].as_u64(),
        }
    }
    pub fn save(&self, id: &str) -> Result<(), String> {
        let file = state(id).ok_or("Unsupported thread ID")?;
        write(&file, self.data())
    }
    fn data(&self) -> Value {
        json!({"limit":self.limit,"used":self.used,"total":self.total,"reserve":self.reserve.map(|r|r.data())})
    }
    pub fn set(&mut self, limit: Option<u64>) {
        if self.limit.is_none() || limit.is_none() {
            self.used = 0;
        }
        self.limit = limit;
    }
    pub fn blocked(&self) -> bool {
        self.limit.is_some_and(|n| self.used >= n)
    }
    // A resumed conversation may have a long history and no previous reading.
    // In that case the first notification contributes only its last model call.
    pub fn observe(&mut self, usage: &Value) -> bool {
        let Some(total) = usage["total"]["totalTokens"].as_u64() else {
            return false;
        };
        let delta = match self.total {
            Some(n) if total == n => return false,
            Some(n) if total > n => total - n,
            _ => usage["last"]["totalTokens"]
                .as_u64()
                .unwrap_or_default()
                .min(total),
        };
        self.total = Some(total);
        if self.limit.is_none() {
            return false;
        }
        self.used = self.used.saturating_add(delta);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn update(total: u64, last: u64) -> Value {
        json!({"total":{"totalTokens":total},"last":{"totalTokens":last}})
    }
    #[test]
    fn new_chat_spends_once_across_turns_and_reloads() {
        let mut b = Budget::draft();
        b.set(Some(500));
        assert!(b.observe(&update(400, 200)));
        assert!(!b.observe(&update(400, 200)));
        assert_eq!(b.used, 400);
        let mut b = Budget::parse(&b.data());
        assert!(!b.blocked());
        b.observe(&update(500, 100));
        assert!(b.blocked());
        b.set(Some(505));
        assert!(!b.blocked());
        assert_eq!(b.used, 500);
        b.set(None);
        assert_eq!(b.used, 0);
        assert!(!b.observe(&update(1200, 700)));
        b.set(Some(1));
        b.observe(&update(1202, 2));
        assert_eq!(b.used, 2);
        assert!(b.blocked());
    }
    #[test]
    fn resumed_thread_does_not_spend_its_history() {
        let mut b = Budget::parse(&Value::Null);
        b.set(Some(100));
        b.observe(&update(70000, 30));
        assert_eq!(b.used, 30);
        assert!(!b.observe(&json!({"total":{"totalTokens":-1}})));
        b.observe(&update(10, 10));
        assert_eq!(b.used, 40);
        assert!(state("../x").is_none());
    }
    #[test]
    fn reserve_roundtrip_and_migration() {
        let mut b = Budget::parse(&json!({"limit":500,"used":25}));
        assert_eq!(b.reserve, None);
        b.reserve = Some(crate::usage::Reserve {
            left: 67,
            window: 10080,
        });
        assert_eq!(Budget::parse(&b.data()).reserve, b.reserve);
        assert_eq!(b.used, 25);
    }
    #[test]
    fn mode_and_meter_are_independent() {
        let s = Settings::parse(&Value::Null);
        assert_eq!((s.display, s.handoff()), (0, None));
        for (m, t) in [(1, 60), (2, 20)] {
            let s = Settings::parse(&json!({"mode":m,"max":25000,"display":3}));
            assert_eq!(s.handoff().unwrap().0, t);
            assert_eq!(s.display, 2);
        }
        for (old, expected) in [(0, 0), (1, 1), (2, 1), (3, 2), (4, 2), (5, 0)] {
            assert_eq!(Settings::parse(&json!({"display":old})).display, expected);
        }
    }
}
