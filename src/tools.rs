//! Discovery is explicit, scoped to the current account and (when loaded)
//! thread. The browser never invokes tools or starts authentication.
mod catalog;
mod dialog;
mod plugins;
mod resources;
use crate::{Client, Event, Phase, Request as Rpc, emit};
use catalog::Group;
use gtk::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mcp,
    Resources,
    Apps,
    Plugins,
}

#[derive(Clone, Copy)]
pub enum Action {
    Open(Kind),
    Load(u64, Kind),
    Filter(u64),
    Close(u64),
    Select(u64, usize),
    Read(u64, usize, usize),
    Dismiss(u64),
    Page(u64, usize, usize),
    Insert(u64, usize, Option<usize>),
}
pub struct Request {
    serial: u64,
    query: Query,
}
enum Query {
    Mcp,
    Read,
    Installed,
    Details(usize),
    Plugins,
    Skills,
}
impl Kind {
    fn query(self) -> Query {
        match self {
            Self::Mcp | Self::Resources => Query::Mcp,
            Self::Apps => Query::Installed,
            Self::Plugins => Query::Plugins,
        }
    }
}
struct Session {
    preview: Option<resources::Preview>,
    dialog: dialog::Dialog,
    kind: Kind,
    thread: Option<String>,
    root: String,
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
                .message("Codex is offline. Reconnect with Ctrl+Shift+L.", true);
            return;
        }
        let dialog = dialog::Dialog::new(self, self.serial + 1, kind);
        self.active.tools.0 = Some(Session {
            preview: None,
            dialog,
            kind,
            thread: self.active.id.clone().filter(|_| self.active.attached),
            root: self.active.path.clone(),
            epoch: self.tasks.navigation,
            serial: 0,
            groups: vec![],
            seen: vec![],
            loaded: false,
            partial: false,
        });
        self.tools_query(kind.query());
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
            Query::Plugins | Query::Skills => {
                let cwds = (!s.root.is_empty()).then_some(&s.root);
                args = json!({"cwds":cwds.as_slice()});
                if matches!(query, Query::Plugins) {
                    "plugin/installed"
                } else {
                    args["forceReload"] = json!(false);
                    "skills/list"
                }
            }
            Query::Read => return, // Reads use the exact catalog entry chosen below.
            Query::Mcp => {
                args["detail"] = json!(if s.kind == Kind::Resources {
                    "full"
                } else {
                    "toolsAndAuthOnly"
                });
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
        if !s.dialog.window.is_visible() || s.epoch != self.tasks.navigation || !self.foreground {
            return;
        }
        let result = &v["result"];
        match req.query {
            Query::Read => {
                if let Some(preview) = &s.preview
                    && preview.serial == req.serial
                {
                    preview.complete(result);
                }
                return;
            }
            _ if s.serial != req.serial => return,
            Query::Plugins => {
                s.partial = plugins::installed(&mut s.groups, result);
                return self.tools_query(Query::Skills);
            }
            Query::Skills => {
                if s.groups.is_empty() && s.partial && !result["data"].is_array() {
                    s.dialog.unavailable(Kind::Plugins);
                    return;
                }
                s.partial |= plugins::skills(&mut s.groups, result, &s.root);
            }
            Query::Mcp | Query::Installed => {
                let field = if s.kind == Kind::Apps { "apps" } else { "data" };
                if let Some(rows) = result[field].as_array() {
                    let free = 1024usize.saturating_sub(s.groups.len());
                    s.partial |= rows.len() > free;
                    if s.kind == Kind::Resources {
                        s.partial |= resources::append(
                            &mut s.groups,
                            &rows[..free.min(rows.len())],
                            s.thread.is_some(),
                        );
                    } else {
                        s.groups.extend(
                            rows.iter()
                                .take(free)
                                .filter_map(|row| Group::parse(s.kind, row)),
                        );
                    }
                    if s.kind == Kind::Apps && !s.groups.is_empty() {
                        return self.tools_query(Query::Details(0));
                    }
                    if matches!(s.kind, Kind::Mcp | Kind::Resources)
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
        if s.kind == Kind::Resources {
            resources::finish(&mut s.groups);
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
            Action::Insert(..)
            | Action::Page(..)
            | Action::Select(..)
            | Action::Read(..)
            | Action::Dismiss(_) => 0,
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
            Action::Dismiss(serial) => {
                if s.preview.as_ref().is_some_and(|p| p.serial == serial) {
                    s.preview = None;
                }
            }
            Action::Read(serial, i, j)
                if s.loaded
                    && s.serial == serial
                    && s.kind == Kind::Resources
                    && s.preview.is_none() =>
            {
                let Some(group) = s.groups.get(i) else {
                    return;
                };
                if self.active.id.as_ref().filter(|_| self.active.attached) != s.thread.as_ref() {
                    s.dialog
                        .message("The thread connection changed. Reopen Resources.");
                    return;
                }
                let Some((entry, resource, params)) =
                    resources::selection(group, j, s.thread.as_deref())
                else {
                    return;
                };
                let serial = self.serial + 1;
                s.preview = Some(resources::Preview::open(
                    &s.dialog.window,
                    &self.active.tx,
                    serial,
                    group,
                    entry,
                    resource,
                ));
                self.request(
                    Rpc::Tools(Request {
                        serial,
                        query: Query::Read,
                    }),
                    "mcpServer/resource/read",
                    params,
                );
            }
            Action::Load(_, kind) => {
                s.preview = None;
                s.kind = kind;
                s.loaded = false;
                s.partial = false;
                s.groups.clear();
                s.seen.clear();
                s.dialog.busy(kind);
                self.tools_query(kind.query());
            }
            Action::Filter(_) if s.loaded => s.render(None, 0),
            Action::Select(serial, i) if s.loaded && s.serial == serial => s.render(Some(i), 0),
            Action::Page(serial, i, start) if s.loaded && s.serial == serial => {
                s.render(Some(i), start)
            }
            Action::Insert(serial, i, tool)
                if s.loaded && s.serial == serial && s.kind != Kind::Resources =>
            {
                let Some(g) = s.groups.get(i) else { return };
                if !matches!(self.active.phase, Phase::Idle | Phase::Running)
                    || !self.ui.prompt.is_editable()
                {
                    s.dialog.message("Wait until the composer is ready.");
                    return;
                }
                if s.kind == Kind::Plugins {
                    let Some((name, path)) = plugins::selection(g, tool) else {
                        return;
                    };
                    if self.active.path != s.root {
                        s.dialog.message("The chat folder changed. Reopen Plugins.");
                        return;
                    }
                    if !self.ui.attachments.skill(name, path) {
                        s.dialog.message(
                            "Wait for pending attachments or remove one before adding a skill.",
                        );
                        return;
                    }
                    self.active.tools.reset();
                    self.ui.prompt.grab_focus();
                    emit(&self.active.tx, Event::Edit);
                    return;
                }
                let Some(reference) = g.reference(s.kind, tool) else {
                    return;
                };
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
