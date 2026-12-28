//! Optional Codex token activity. Account limits still come exclusively
//! from rateLimits, never from a token count, credit estimate or chart.
mod panel;
mod plot;
use crate::{Client, Event, Request, emit, inbox, status::number};
use gtk::glib;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub enum Action {
    Open,
    Load(u64, bool),
    Timeout(u64),
    Close(u64),
}
pub struct Query {
    id: u64,
    login: u64,
    thread: Option<String>,
}
impl Query {
    fn params(&self) -> Value {
        if let Some(thread) = &self.thread {
            json!({"threadId":thread})
        } else {
            json!({})
        }
    }
    fn read<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        if !value["error"].is_null() {
            return None;
        }
        let data = &value["result"];
        match &self.thread {
            None if data["summary"].is_object() => Some(data),
            Some(thread) if data["threadUsage"]["threadId"].as_str() == Some(thread) => {
                Some(&data["threadUsage"])
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct State {
    generation: u64,
    panel: Option<panel::Panel>,
    pending: Option<u64>,
}
impl State {
    pub fn close(&mut self) {
        self.panel.take();
        self.pending = None;
    }
}

impl Client {
    pub fn refresh_stats_limits(&self) {
        if let Some(p) = &self.stats.panel {
            p.limits(self);
        }
    }
    fn stats_thread(&self) -> Option<String> {
        self.active
            .id
            .as_ref()
            .filter(|id| !self.web.active && inbox::valid_id(id))
            .cloned()
    }
    pub fn stats_action(&mut self, a: Action) {
        if let Action::Timeout(id) = a {
            if matches!(self.pending.get(&id), Some(Request::Stats(_))) {
                self.pending.remove(&id);
                if self.stats.pending == Some(id)
                    && let Some(p) = &self.stats.panel
                {
                    self.stats.pending = None;
                    p.unavailable("The usage request timed out. Refresh to try again.");
                }
            }
            return;
        }
        if !self.foreground {
            return;
        }
        let thread = match a {
            Action::Open => {
                self.stats.generation += 1;
                self.stats.panel = Some(panel::Panel::open(
                    self,
                    self.stats.generation,
                    self.stats_thread().is_some(),
                ));
                false
            }
            Action::Close(g) if g == self.stats.generation => {
                self.stats.close();
                return;
            }
            Action::Load(g, chat) if g == self.stats.generation && self.stats.panel.is_some() => {
                chat
            }
            _ => return,
        };
        // One in-flight view. Retire a superseded request, including the
        // reply from an earlier opening of the same chat.
        self.pending.retain(|_, r| !matches!(r, Request::Stats(_)));
        self.stats.pending = None;
        let p = self.stats.panel.as_ref().unwrap();
        p.prepare(self, thread);
        if !self.ready || self.identity["account"]["type"] != "chatgpt" {
            p.unavailable("Account activity requires a ChatGPT sign-in on the Codex server.");
            return;
        }
        let thread = if thread {
            let Some(id) = self.stats_thread() else {
                p.unavailable("Open a saved Codex chat to see its estimates.");
                return;
            };
            Some(id)
        } else {
            None
        };
        self.usage_read();
        let id = self.serial + 1;
        let query = Query {
            id,
            login: self.login,
            thread,
        };
        let args = query.params();
        self.stats.pending = Some(id);
        self.request(Request::Stats(query), "account/usage/read", args);
        let tx = self.active.tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(20), move || {
            emit(&tx, Event::Stats(Action::Timeout(id)))
        });
    }
    pub fn stats_reply(&mut self, q: Query, v: &Value) {
        if self.stats.pending != Some(q.id) {
            return;
        }
        self.stats.pending = None;
        let Some(p) = &self.stats.panel else { return };
        if self.login != q.login || (q.thread.is_some() && self.stats_thread() != q.thread) {
            self.stats.close();
            return;
        }
        match (q.thread.is_some(), q.read(v)) {
            (false, Some(data)) => p.account(data),
            (true, Some(data)) => p.thread(data),
            (false, None) => p.unavailable("The Codex server didn’t return account token history."),
            (true, None) => {
                p.unavailable("The Codex server has no estimate available for this chat.")
            }
        }
    }
}

// Ignore missing and malformed data. Keep reported zero days. Sort by
// calendar date and do not invent days for gaps in a server response.
#[derive(Clone, Debug, PartialEq)]
struct Day {
    date: String,
    short: String,
    tokens: u64,
}
fn date_key(raw: &str) -> Option<&str> {
    let date = raw.get(..10)?;
    if raw.len() > 10
        && (raw.as_bytes()[10] != b'T' || glib::DateTime::from_iso8601(raw, None).is_err())
    {
        return None;
    }
    if !date.as_bytes().iter().enumerate().all(|(i, b)| {
        if i == 4 || i == 7 {
            *b == b'-'
        } else {
            b.is_ascii_digit()
        }
    }) {
        return None;
    }
    glib::DateTime::from_utc(
        date[..4].parse().ok()?,
        date[5..7].parse().ok()?,
        date[8..].parse().ok()?,
        0,
        0,
        0.,
    )
    .ok()?;
    Some(date)
}
fn days(data: &Value) -> Vec<Day> {
    let mut entries = BTreeMap::new();
    for row in crate::transcript::items(&data["dailyUsageBuckets"]) {
        if let Some(date) = row["startDate"].as_str().and_then(date_key)
            && let Some(tokens) = row["tokens"].as_u64()
        {
            entries.insert(date, tokens);
        }
    }
    entries
        .into_iter()
        .map(|(date, tokens)| Day {
            date: date.into(),
            short: date[8..].into(),
            tokens,
        })
        .collect()
}
fn count(v: &Value) -> String {
    v.as_u64().map(number).unwrap_or_else(|| "—".into())
}
fn duration(v: &Value) -> String {
    let Some(s) = v.as_u64() else {
        return "—".into();
    };
    if s >= 3600 {
        format!("{}h {}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}
// Amounts are supplied as integers in millionths. Preserve small nonzero
// amounts without rounding to zero or implying a final bill.
fn amount(v: &Value, usd: bool) -> String {
    let Some(n) = v.as_u64() else {
        return "—".into();
    };
    let mut fraction = format!("{:06}", n % 1_000_000);
    while fraction.ends_with('0') && fraction.len() > 2 {
        fraction.pop();
    }
    format!(
        "{}{}.{}",
        if usd { "$" } else { "" },
        number(n / 1_000_000),
        fraction
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_keeps_only_valid_unique_supplied_dates() {
        let data = json!({"dailyUsageBuckets":[
            {"startDate":"2024-02-29","tokens":4},{"startDate":"2025-02-29","tokens":99},
            {"startDate":"2023-12-31T23:59:59-08:00","tokens":0},
            {"startDate":"x","tokens":7},{"startDate":"2024-02-29","tokens":9},
            {"startDate":"2024-02-28","tokens":-2},{"startDate":"2024-02-28","tokens":null}
        ]});
        let d = days(&data);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].date.as_str(), d[0].tokens), ("2023-12-31", 0));
        assert_eq!((d[1].date.as_str(), d[1].tokens), ("2024-02-29", 9));
    }
    #[test]
    fn monetary_fields_do_not_conflate_unknown_zero_and_fraction() {
        assert_eq!(amount(&Value::Null, true), "—");
        assert_eq!(amount(&json!(0), true), "$0.00");
        assert_eq!(amount(&json!(5), true), "$0.000005");
        assert_eq!(amount(&json!(1234100000), false), "1,234.10");
        assert_eq!(amount(&json!(-1), false), "—");
        assert_eq!(duration(&json!(4332)), "1h 12m");
    }
    #[test]
    fn never_use_another_chats_estimate() {
        let all = Query {
            id: 7,
            login: 1,
            thread: None,
        };
        let chat = Query {
            id: 9,
            login: 1,
            thread: Some("a".into()),
        };
        let data = json!({"result":{"summary":{},"threadUsage":{"threadId":"b"}}});
        assert!(all.read(&data).is_some());
        assert!(chat.read(&data).is_none());
        assert_eq!(all.params(), json!({}));
        assert_eq!(chat.params(), json!({"threadId":"a"}));
    }
}
