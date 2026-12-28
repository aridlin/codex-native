//! Discovery is explicit, scoped to the current account and (when loaded)
//! thread. The browser never invokes tools or starts authentication.
mod catalog;
mod dialog;
use crate::{Client, Event, Phase, Request as Rpc, emit};
use catalog::Group;
use gtk::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mcp,
    Apps,
}

#[derive(Clone, Copy)]
pub enum Action {
    Open(Kind),
    Load(u64, Kind),
    Filter(u64),
    Close(u64),
    Select(u64, usize),
    Page(u64, usize, usize),
    Insert(u64, usize, Option<usize>),
}
pub struct Request {
    serial: u64,
    query: Query,
}
enum Query {
    Mcp,
    Installed,
    Details(usize),
}
struct Session {
    dialog: dialog::Dialog,
    kind: Kind,
    thread: Option<String>,
    epoch: u64,
    serial: u64,
    groups: Vec<Group>,
    seen: Vec<String>,
    loaded: bool,
    partial: bool,
}
#[derive(Default)]
pub struct State(Option<Session>);
impl State {
    pub fn reset(&mut self) {
        self.0 = None;
    }
}

impl Client {
    pub fn tools_open(&mut self, kind: Kind) {
        if !self.foreground || self.web.active {
            return;
        }
        if !self.ready {
            self.ui
                .message("Codex is offline. Reopen this window to reconnect.", true);
            return;
        }
        let dialog = dialog::Dialog::new(self, self.serial + 1, kind);
        self.active.tools.0 = Some(Session {
            dialog,
            kind,
            thread: self.active.id.clone().filter(|_| self.active.attached),
            epoch: self.tasks.navigation,
            serial: 0,
            groups: vec![],
            seen: vec![],
            loaded: false,
            partial: false,
        });
        self.tools_query(if kind == Kind::Mcp {
            Query::Mcp
        } else {
            Query::Installed
        });
    }
    fn tools_query(&mut self, query: Query) {
        let Some(s) = self.active.tools.0.as_mut() else {
            return;
        };
        let mut args = json!({});
        if let Some(id) = &s.thread {
            args["threadId"] = json!(id)
        }
        let method = match query {
            Query::Mcp => {
                args["detail"] = json!("toolsAndAuthOnly");
                args["limit"] = json!(40);
                if let Some(c) = s.seen.last() {
                    args["cursor"] = json!(c)
                }
                "mcpServerStatus/list"
            }
            Query::Installed => "app/installed",
            Query::Details(start) => {
                args["appIds"] = json!(
                    s.groups
                        .iter()
                        .skip(start)
                        .take(100)
                        .map(|g| &g.id)
                        .collect::<Vec<_>>()
                );
                args["includeTools"] = json!(true);
                "app/read"
            }
        };
        s.serial = self.serial + 1;
        let serial = s.serial;
        self.request(Rpc::Tools(Request { serial, query }), method, args);
    }
    pub fn tools_reply(&mut self, req: Request, v: &Value) {
        let Some(s) = self.active.tools.0.as_mut() else {
            return;
        };
        if s.serial != req.serial
            || !s.dialog.window.is_visible()
            || s.epoch != self.tasks.navigation
            || !self.foreground
        {
            return;
        }
        let result = &v["result"];
        match req.query {
            Query::Mcp | Query::Installed => {
                let field = if s.kind == Kind::Mcp { "data" } else { "apps" };
                if let Some(rows) = result[field].as_array() {
                    let free = 1024usize.saturating_sub(s.groups.len());
                    s.partial |= rows.len() > free;
                    s.groups.extend(
                        rows.iter()
                            .take(free)
                            .filter_map(|row| Group::parse(s.kind, row)),
                    );
                    if s.kind == Kind::Apps && !s.groups.is_empty() {
                        return self.tools_query(Query::Details(0));
                    }
                    if s.kind == Kind::Mcp
                        && let Some(cursor) =
                            result["nextCursor"].as_str().filter(|s| !s.is_empty())
                    {
                        if s.seen.len() < 64
                            && s.groups.len() < 1024
                            && !s.seen.iter().any(|c| c == cursor)
                        {
                            s.seen.push(cursor.into());
                            return self.tools_query(Query::Mcp);
                        }
                        s.partial = true;
                    }
                } else if s.groups.is_empty() {
                    s.dialog.unavailable(s.kind);
                    return;
                } else {
                    s.partial = true
                }
            }
            Query::Details(start) => {
                if let Some(apps) = result["apps"].as_array() {
                    for app in apps {
                        if let Some(g) = s
                            .groups
                            .iter_mut()
                            .skip(start)
                            .take(100)
                            .find(|g| app["id"] == g.id)
                        {
                            g.enrich(app)
                        }
                    }
                    s.partial |= result["missingAppIds"]
                        .as_array()
                        .is_some_and(|a| !a.is_empty());
                    if start + 100 < s.groups.len() {
                        return self.tools_query(Query::Details(start + 100));
                    }
                } else {
                    s.partial = true
                }
            }
        }
        s.groups
            .sort_by_cached_key(|g| (!g.enabled, g.name.to_lowercase()));
        s.loaded = true;
        s.render(None, 0);
    }
    pub fn tools_action(&mut self, a: Action) {
        let generation = match a {
            Action::Open(kind) => return self.tools_open(kind),
            Action::Close(id) => {
                if self
                    .active
                    .tools
                    .0
                    .as_ref()
                    .is_some_and(|s| s.dialog.id == id)
                {
                    self.active.tools.reset()
                }
                return;
            }
            Action::Filter(id) | Action::Load(id, _) => id,
            Action::Insert(_, _, _) | Action::Page(..) | Action::Select(_, _) => 0,
        };
        let Some(s) = self.active.tools.0.as_mut() else {
            return;
        };
        if !self.foreground
            || !self.ready
            || self.web.active
            || s.epoch != self.tasks.navigation
            || !s.dialog.window.is_visible()
        {
            return;
        }
        if generation != 0 && generation != s.dialog.id {
            return;
        }
        match a {
            Action::Load(_, kind) => {
                s.kind = kind;
                s.loaded = false;
                s.partial = false;
                s.groups.clear();
                s.seen.clear();
                s.dialog.busy(kind);
                self.tools_query(if kind == Kind::Mcp {
                    Query::Mcp
                } else {
                    Query::Installed
                });
            }
            Action::Filter(_) if s.loaded => s.render(None, 0),
            Action::Select(serial, i) if s.loaded && s.serial == serial => s.render(Some(i), 0),
            Action::Page(serial, i, start) if s.loaded && s.serial == serial => {
                s.render(Some(i), start)
            }
            Action::Insert(serial, i, tool) if s.loaded && s.serial == serial => {
                let Some(g) = s.groups.get(i) else { return };
                let Some(reference) = g.reference(s.kind, tool) else {
                    return;
                };
                if !matches!(self.active.phase, Phase::Idle | Phase::Running)
                    || !self.ui.prompt.is_editable()
                {
                    s.dialog.message("Wait until the composer is ready.");
                    return;
                }
                if s.kind == Kind::Apps && !self.ui.attachments.app(&g.name, &g.id) {
                    s.dialog.message(
                        "Wait for pending attachments or remove one before adding an app.",
                    );
                    return;
                }
                let b = self.ui.prompt.buffer();
                let mut at = b.iter_at_offset(b.cursor_position());
                let mut prev = at;
                let space = if prev.backward_char() && !prev.char().is_whitespace() {
                    " "
                } else {
                    ""
                };
                b.insert(&mut at, &format!("{space}{reference} "));
                b.place_cursor(&at);
                self.active.tools.reset();
                self.ui.prompt.grab_focus();
                emit(&self.active.tx, Event::Edit);
            }
            _ => {}
        }
    }
}
impl Session {
    fn render(&self, which: Option<usize>, start: usize) {
        self.dialog.render(
            &self.groups,
            self.serial,
            self.kind,
            which,
            self.partial,
            start,
        )
    }
}
