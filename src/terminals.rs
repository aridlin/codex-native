//! Manage only the Codex terminals of this thread. OS PIDs are display-only.
mod dialog;

use crate::{Client, Request as Rpc};
use gtk::prelude::*;
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    process: String,
    item: String,
    cwd: String,
    command: String,
}

#[derive(Debug)]
struct Terminal {
    id: Identity,
    stats: String,
}

fn field(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
}

impl Terminal {
    fn parse(v: &Value) -> Option<Self> {
        let id = Identity {
            process: field(&v["processId"])?.into(),
            item: field(&v["itemId"])?.into(),
            cwd: field(&v["cwd"])?.into(),
            command: field(&v["command"])?.into(),
        };
        let mut stats = vec![format!("SESSION {}", id.process)];
        if let Some(pid) = v["osPid"].as_u64() {
            stats.push(format!("PID {pid}"));
        }
        if let Some(cpu) = v["cpuPercent"].as_f64() {
            stats.push(format!("CPU {cpu:.1}%"));
        }
        if let Some(kb) = v["rssKb"].as_u64() {
            stats.push(format!("{:.1} MiB", kb as f64 / 1024.));
        }
        Some(Self {
            id,
            stats: stats.join("  ·  "),
        })
    }
}

#[derive(Default, Debug)]
struct Page {
    rows: Vec<Terminal>,
    next: Option<String>,
}

impl Page {
    fn parse(result: &Value, cursors: &[String]) -> Option<Self> {
        let mut rows = vec![];
        let mut ids = std::collections::HashSet::new();
        for v in result["data"].as_array()? {
            let term = Terminal::parse(v)?;
            if !ids.insert(term.id.process.clone()) {
                return None;
            }
            rows.push(term);
        }
        let next = match &result["nextCursor"] {
            Value::Null => None,
            v => {
                let next = field(v)?.to_owned();
                if cursors.contains(&next) {
                    return None;
                }
                Some(next)
            }
        };
        Some(Self { rows, next })
    }

    fn confirms(&self, selected: &Terminal) -> bool {
        self.rows.iter().any(|t| t.id == selected.id)
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    Closed(u64),
    Refresh(u64),
    Next(u64),
    Previous(u64),
    Stop(u64, usize),
}

#[derive(Debug)]
enum Transition {
    Show(Page, &'static str),
    CheckPassed(String),
    Reload(&'static str),
}

#[derive(Debug)]
enum Operation {
    List(&'static str),
    Check(usize),
    Stop(String),
}

impl Operation {
    fn rpc(&self, thread: &str, cursors: &[String]) -> (&'static str, Value) {
        match self {
            Self::List(_) | Self::Check(_) => (
                "thread/backgroundTerminals/list",
                json!({"threadId":thread,"cursor":cursors.last(),"limit":12}),
            ),
            Self::Stop(process) => (
                "thread/backgroundTerminals/terminate",
                json!({"threadId":thread,"processId":process}),
            ),
        }
    }
    fn response<'a>(
        self,
        page: &Page,
        cursors: &[String],
        reply: &'a Value,
    ) -> Result<Transition, &'a str> {
        if !reply["error"].is_null() {
            return Err(error(reply));
        }
        let result = &reply["result"];
        if let Self::Stop(_) = self {
            let note = match result["terminated"].as_bool() {
                Some(true) => "Terminal stopped.",
                Some(false) => "Terminal already exited.",
                None => return Err(error(reply)),
            };
            return Ok(Transition::Reload(note));
        }
        let fresh = Page::parse(result, cursors).ok_or_else(|| error(reply))?;
        let note = match self {
            Self::List(note) => note,
            Self::Check(i) => {
                // A stop accepts only a process ID. Re-read the same page and
                // require the originating tool item and command to still match.
                if let Some(target) = page.rows.get(i)
                    && fresh.confirms(target)
                {
                    return Ok(Transition::CheckPassed(target.id.process.clone()));
                }
                "Selection changed or exited. No terminal was stopped."
            }
            Self::Stop(_) => unreachable!(),
        };
        Ok(Transition::Show(fresh, note))
    }
}

pub struct Request {
    serial: u64,
    op: Operation,
}

struct Session {
    dialog: dialog::Dialog,
    thread: String,
    epoch: u64,
    serial: u64,
    cursors: Vec<String>,
    page: Page,
    busy: bool,
}

#[derive(Default)]
pub struct State(Option<Session>);

impl State {
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

fn error(reply: &Value) -> &str {
    match field(&reply["error"]["message"]) {
        Some(m) if m.contains("thread not found") => {
            "This chat has no loaded session here. Only commands running in this Codex session are available."
        }
        Some(m) => m,
        None => "The server returned an invalid terminal response.",
    }
}

impl Client {
    pub fn terminals_open(&mut self) {
        if !self.foreground || self.web.active {
            return;
        }
        if !self.ready {
            self.ui
                .message("Codex is offline. Reopen this window to reconnect.", true);
            return;
        }
        let Some(thread) = self.active.id.clone() else {
            self.ui
                .message("Start a Codex chat to see its background terminals.", false);
            return;
        };
        let dialog = dialog::Dialog::new(self, self.serial + 1);
        self.active.terminals.0 = Some(Session {
            dialog,
            thread,
            epoch: self.tasks.navigation,
            serial: 0,
            cursors: vec![],
            page: Page::default(),
            busy: false,
        });
        self.terminals_send(Operation::List(""));
    }

    fn terminal_session(&mut self) -> Option<&mut Session> {
        let s = self.active.terminals.0.as_mut()?;
        if !self.foreground
            || self.web.active
            || !self.ready
            || self.tasks.navigation != s.epoch
            || self.active.id.as_ref() != Some(&s.thread)
            || !s.dialog.window.is_visible()
        {
            self.active.terminals.reset();
            return None;
        }
        self.active.terminals.0.as_mut()
    }

    fn terminals_send(&mut self, op: Operation) {
        let serial = self.serial + 1;
        let Some(s) = self.terminal_session() else {
            return;
        };
        let (method, args) = op.rpc(&s.thread, &s.cursors);
        s.busy = true;
        s.serial = serial;
        s.dialog.loading(match op {
            Operation::List(_) => "Refreshing terminals…",
            Operation::Check(_) => "Checking the selected terminal…",
            Operation::Stop(_) => "Stopping the selected terminal…",
        });
        self.request(Rpc::Terminals(Request { serial, op }), method, args);
    }

    pub fn terminals_action(&mut self, action: Action) {
        if let Action::Open = action {
            return self.terminals_open();
        }
        if let Action::Closed(generation) = action {
            if self
                .active
                .terminals
                .0
                .as_ref()
                .is_some_and(|s| s.dialog.generation == generation)
            {
                self.active.terminals.reset();
            }
            return;
        }
        let Some(s) = self.terminal_session() else {
            return;
        };
        if s.busy {
            return;
        }
        match action {
            Action::Next(g) if g == s.dialog.generation => {
                let Some(next) = s.page.next.take() else {
                    return;
                };
                s.cursors.push(next);
            }
            Action::Previous(g) if g == s.dialog.generation && !s.cursors.is_empty() => {
                s.cursors.pop();
            }
            Action::Refresh(g) if g == s.dialog.generation => {}
            Action::Stop(serial, index) if serial == s.serial && index < s.page.rows.len() => {
                return self.terminals_send(Operation::Check(index));
            }
            _ => return,
        }
        self.terminals_send(Operation::List(""));
    }

    pub fn terminals_reply(&mut self, req: Request, reply: &Value) {
        let Some(s) = self.terminal_session() else {
            return;
        };
        if !s.busy || s.serial != req.serial {
            return;
        }
        s.busy = false;
        match req.op.response(&s.page, &s.cursors, reply) {
            Ok(Transition::CheckPassed(process)) => self.terminals_send(Operation::Stop(process)),
            Ok(Transition::Reload(note)) => {
                s.cursors.clear();
                self.terminals_send(Operation::List(note));
            }
            Ok(Transition::Show(page, note)) => {
                s.page = page;
                s.dialog
                    .render(&s.page, s.cursors.len(), note, false, s.serial);
            }
            Err(reason) => {
                s.page = Page::default();
                s.dialog
                    .render(&s.page, s.cursors.len(), reason, true, s.serial);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Value {
        json!({"command":"sleep 60","cwd":"/test","itemId":"call_a","processId":"50451",
            "osPid":999,"cpuPercent":0.0,"rssKb":2048})
    }

    #[test]
    fn list_keeps_opaque_cursor_and_optional_metrics() {
        let mut entry = item();
        let data = json!({"data":[entry],"nextCursor":"a/b+c"});
        let page = Page::parse(&data, &[]).unwrap();
        assert_eq!(
            page.rows[0].stats,
            "SESSION 50451  ·  PID 999  ·  CPU 0.0%  ·  2.0 MiB"
        );
        let cursors = [page.next.unwrap()];
        let list = Operation::List("").rpc("chat", &cursors);
        assert_eq!(
            list,
            (
                "thread/backgroundTerminals/list",
                json!({"threadId":"chat","cursor":"a/b+c","limit":12})
            )
        );
        assert_eq!(Operation::Check(0).rpc("chat", &cursors), list);
        assert!(Page::parse(&data, &cursors).is_none());
        for key in ["osPid", "cpuPercent", "rssKb"] {
            entry[key] = Value::Null;
        }
        assert_eq!(Terminal::parse(&entry).unwrap().stats, "SESSION 50451");
    }

    #[test]
    fn refuse_ambiguous_or_malformed_identity() {
        assert!(Page::parse(&json!({"data":[item(),item()]}), &[]).is_none());
        for key in ["processId", "itemId", "command", "cwd"] {
            let mut t = item();
            t[key] = json!("a\0b");
            assert!(Terminal::parse(&t).is_none());
            t[key] = Value::Null;
            assert!(Terminal::parse(&t).is_none());
        }
    }

    #[test]
    fn stop_rechecks_item_ignores_changing_metrics_and_never_uses_os_pid() {
        let page = Page::parse(&json!({"data":[item()]}), &[]).unwrap();
        let check = |v| {
            Operation::Check(0)
                .response(&page, &[], &json!({"result":{"data":[v]}}))
                .unwrap()
        };
        let mut refreshed = item();
        refreshed["cpuPercent"] = json!(13.5);
        let Transition::CheckPassed(process) = check(refreshed) else {
            panic!()
        };
        assert_eq!(
            Operation::Stop(process).rpc("chat", &[]),
            (
                "thread/backgroundTerminals/terminate",
                json!({"threadId":"chat","processId":"50451"})
            )
        );
        for key in ["itemId", "processId", "command", "cwd"] {
            let mut other = item();
            other[key] = json!("different");
            assert!(matches!(check(other), Transition::Show(..)));
        }
        assert!(matches!(
            Operation::Check(0).response(&page, &[], &json!({"result":{"data":[]}})),
            Ok(Transition::Show(..))
        ));
    }

    #[test]
    fn distinguish_stopped_exited_and_server_error() {
        let stop = || Operation::Stop("50451".into());
        let page = Page::default();
        for (terminated, message) in [
            (true, "Terminal stopped."),
            (false, "Terminal already exited."),
        ] {
            assert!(
                matches!(stop().response(&page,&[],&json!({"result":{"terminated":terminated}})),Ok(Transition::Reload(note)) if note==message)
            );
        }
        assert!(stop().response(&page, &[], &json!({"result":{}})).is_err());
        assert_eq!(
            stop()
                .response(&page, &[], &json!({"error":{"message":"Unavailable"}}))
                .unwrap_err(),
            "Unavailable"
        );
    }
}
