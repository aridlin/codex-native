//! An explicit, local interactive terminal. Only keyboard input from VTE is
//! routed to this process. No chat turn, attachments or shell history file.
mod panel;
pub mod pty;
mod vte;
use crate::{Client, Event, Request as Rpc, Sender, emit};
use gtk::glib;
use panel::Panel;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone)]
pub enum Action {
    Open,
    Start(u64),
    Layout(u64),
    Closed(u64),
    Input(u64, Vec<u8>),
    Copy(u64),
    Paste(u64),
    Confirm(u64, bool),
    Stop(u64, String, bool),
}
pub enum Request {
    Run(String),
    Write(String),
    Resize(String),
    Stop(String),
}
impl Action {
    pub fn input_only(&self) -> bool {
        matches!(
            self,
            Self::Input(..) | Self::Layout(_) | Self::Copy(_) | Self::Paste(_)
        )
    }
}
impl Request {
    pub fn acknowledgement(&self) -> bool {
        matches!(self, Self::Write(_) | Self::Resize(_))
    }
}
#[derive(Default)]
pub struct State(Option<Session>);
struct Session {
    token: u64,
    page: u64,
    navigation: u64,
    path: String,
    write: bool,
    panel: Panel,
    id: Option<String>,
    size: (u16, u16),
    closing: bool,
    stopping: bool,
    asking: bool,
}
impl State {
    pub fn busy(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.id.is_some())
    }
}
impl Session {
    fn current(&self, c: &Client) -> bool {
        !c.web.active
            && self.page == c.active.tx.page
            && self.navigation == c.tasks.navigation
            && self.path == c.active.path
            && self.write == (c.ui.mode.selected() == 1)
    }
}
fn launch(exe: &str, path: &str, write: bool, id: &str, (cols, rows): (u16, u16)) -> Value {
    // The server PTY does not always have a foreground process group.
    // util-linux script supplies a controlling PTY for Bash job control.
    let sandbox = if write {
        json!({"type":"workspaceWrite","writableRoots":[path],"networkAccess":false,
        "excludeSlashTmp":true,"excludeTmpdirEnvVar":true})
    } else {
        json!({"type":"readOnly","networkAccess":false})
    };
    json!({"command":[exe,"--workspace-pty"],
        "cwd":path,"processId":id,"tty":true,"disableTimeout":true,"disableOutputCap":true,
        "sandboxPolicy":sandbox,"env":{"SHELL":"/bin/bash","TERM":"xterm-256color","PS1":"codex> ","HISTFILE":"/dev/null","BASH_ENV":null,"ENV":null,"PROMPT_COMMAND":null},
        "size":{"cols":cols,"rows":rows}})
}
impl Client {
    pub fn close_console(&mut self) {
        if let Some(s) = self.console.0.take() {
            s.panel.destroy();
            if let Some(id) = s.id
                && self.server.connected()
            {
                self.request(
                    Rpc::Console(Request::Stop(id.clone())),
                    "command/exec/terminate",
                    json!({"processId":id}),
                );
            }
        }
    }
    fn console_open(&mut self) {
        if !self.foreground {
            return;
        }
        if let Some(s) = self.console.0.as_ref()
            && (s.id.is_some() || s.current(self))
        {
            s.panel.show();
            return;
        }
        if self.web.active || !self.ready {
            self.ui
                .message("Open a connected Codex chat to use the terminal.", false);
            return;
        }
        self.close_console();
        self.serial += 1;
        let token = self.serial;
        let write = self.ui.mode.selected() == 1;
        let Some(panel) = Panel::new(&self.ui.window, &self.active.tx, token, write) else {
            self.ui.message(
                "Install the GTK 4 VTE library (vte4) and reopen Codex Native.",
                true,
            );
            return;
        };
        panel.cwd(&self.active.path);
        panel.screen.feed(b"\x1b[1;32mWorkspace terminal\x1b[0m\r\n\r\nStart a Bash session in this chat's folder.\r\nOnly commands you type here go to the shell.\r\n\r\nCtrl Shift C   Copy selection\r\nCtrl Shift V   Paste\r\nCtrl D         Exit shell\r\nCtrl `         Hide or show terminal\r\n");
        panel.show();
        self.console.0 = Some(Session {
            panel,
            token,
            write,
            page: self.active.tx.page,
            navigation: self.tasks.navigation,
            path: self.active.path.clone(),
            id: None,
            size: (0, 0),
            closing: false,
            stopping: false,
            asking: false,
        });
    }
    fn console_start(&mut self, token: u64) {
        let Some(s) = self
            .console
            .0
            .as_ref()
            .filter(|s| s.token == token && s.id.is_none())
        else {
            return;
        };
        if !s.current(self) || !self.ready {
            s.panel
                .status("Chat or permissions changed. Reopen the terminal.");
            return;
        }
        if !self.ensure_project() || !Path::new(&self.active.path).is_absolute() {
            if let Some(s) = &self.console.0 {
                s.panel
                    .status("Folder unavailable. Check your workspace settings.");
            }
            return;
        }
        let s = self.console.0.as_mut().unwrap();
        let Some(exe) = std::env::current_exe()
            .ok()
            .filter(|e| e.is_absolute() && e.is_file())
            .and_then(|path| path.into_os_string().into_string().ok())
        else {
            s.panel
                .status("Reopen Codex Native before starting a terminal.");
            return;
        };
        s.path = self.active.path.clone();
        s.panel.cwd(&s.path);
        let id = format!("native-terminal-{}", glib::uuid_string_random());
        s.size = s.panel.screen.size();
        s.id = Some(id.clone());
        s.stopping = false;
        s.closing = false;
        s.asking = false;
        s.panel.screen.clear();
        s.panel
            .screen
            .feed(b"\x1b[1;32mBash\x1b[0m   /   Ctrl C interrupts   /   Ctrl D exits\r\n\r\n");
        s.panel.running(true);
        s.panel.status(&format!(
            "Bash  ·  {} × {}  ·  Network off",
            s.size.0, s.size.1
        ));
        let params = launch(&exe, &s.path, s.write, &id, s.size);
        self.request(Rpc::Console(Request::Run(id)), "command/exec", params);
    }
    pub fn console_action(&mut self, a: Action) {
        let token = match &a {
            Action::Open => return self.console_open(),
            Action::Start(n) => return self.console_start(*n),
            Action::Input(n, _)
            | Action::Confirm(n, _)
            | Action::Stop(n, ..)
            | Action::Layout(n)
            | Action::Copy(n)
            | Action::Paste(n)
            | Action::Closed(n) => *n,
        };
        let Some(s) = self.console.0.as_mut().filter(|s| s.token == token) else {
            return;
        };
        if matches!(a, Action::Copy(_)) {
            s.panel.screen.copy();
            return;
        }
        if matches!(a, Action::Closed(_)) && s.id.is_none() {
            self.console.0 = None;
            return;
        }
        let Some(id) = s.id.clone().filter(|_| !s.stopping) else {
            return;
        };
        match a {
            Action::Paste(_) => s.panel.screen.paste(),
            Action::Input(_, bytes) => {
                if bytes.len() > 1024 * 1024 {
                    s.panel.status("Paste exceeds 1 MiB.");
                    return;
                }
                for data in bytes.chunks(16 * 1024) {
                    self.request(
                        Rpc::Console(Request::Write(id.clone())),
                        "command/exec/write",
                        json!({"processId":id,"deltaBase64":glib::base64_encode(data).as_str()}),
                    );
                }
            }
            Action::Layout(_) => {
                let (cols, rows) = s.panel.screen.size();
                if (cols, rows) != s.size {
                    s.size = (cols, rows);
                    s.panel
                        .status(&format!("Bash  ·  {cols} × {rows}  ·  Network off"));
                    self.request(
                        Rpc::Console(Request::Resize(id.clone())),
                        "command/exec/resize",
                        json!({"processId":id,"size":{"cols":cols,"rows":rows}}),
                    );
                }
            }
            Action::Confirm(_, exit) if !s.asking => {
                s.asking = true;
                let tx = self.active.tx.clone();
                gtk::AlertDialog::builder()
                    .message("Stop this terminal?")
                    .detail("This ends Bash and interrupts commands running in this shell.")
                    .buttons(["Keep running", "Stop"])
                    .default_button(0)
                    .cancel_button(0)
                    .build()
                    .choose(
                        Some(&s.panel.window),
                        gtk::gio::Cancellable::NONE,
                        move |r| {
                            emit(
                                &tx,
                                Event::Console(if matches!(r, Ok(1)) {
                                    Action::Stop(token, id, exit)
                                } else {
                                    Action::Stop(token, String::new(), false)
                                }),
                            );
                        },
                    );
            }
            Action::Stop(_, target, exit) => {
                s.asking = false;
                if target != id {
                    return;
                }
                s.closing = exit;
                s.stopping = true;
                s.panel.screen.enable(false);
                s.panel.status("Stopping shell…");
                self.request(
                    Rpc::Console(Request::Stop(id.clone())),
                    "command/exec/terminate",
                    json!({"processId":id}),
                );
            }
            _ => {}
        }
    }
    pub fn console_output(&self, p: &Value) {
        if let Some(s) = self.console.0.as_ref()
            && let Some(id) = &s.id
            && p["processId"] == *id
            && let Some(text) = p["deltaBase64"]
                .as_str()
                .filter(|v| v.len() <= 2 * 1024 * 1024 && !v.contains('\0'))
        {
            s.panel.screen.feed(&glib::base64_decode(text));
            if p["capReached"] == true {
                s.panel.status("Server truncated the output.");
            }
        }
    }
    pub fn console_reply(&mut self, req: Request, v: &Value) {
        let id = match &req {
            Request::Run(id) | Request::Write(id) | Request::Stop(id) | Request::Resize(id) => id,
        };
        let Some(s) = self
            .console
            .0
            .as_mut()
            .filter(|s| s.id.as_ref() == Some(id))
        else {
            return;
        };
        let error = !v["error"].is_null();
        match req {
            Request::Run(_) => {
                s.id = None;
                if s.closing {
                    return self.close_console();
                }
                s.panel.running(false);
                let message = if let Some(code) = v["result"]["exitCode"].as_i64() {
                    format!("Shell exited  ·  Code {code}")
                } else {
                    format!(
                        "Shell unavailable  ·  {}",
                        v["error"]["message"]
                            .as_str()
                            .unwrap_or("Check the installed Codex version and util-linux.")
                    )
                };
                s.panel.status(&message);
            }
            Request::Stop(_) if error => {
                s.closing = false;
                s.stopping = false;
                s.panel.status("Could not stop the shell. Try Ctrl D.");
                s.panel.screen.enable(true);
            }
            Request::Write(_) if error => s
                .panel
                .status("Input unavailable. Check the shell before retrying."),
            Request::Resize(_) if error => s.panel.status("Server could not resize this terminal."),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_pty_uses_an_argv_and_no_chat_payload() {
        let cwd = "/example/path with ' and $";
        let args = launch("/bin/client", cwd, false, "first", (81, 15));
        assert_eq!(args["command"], json!(["/bin/client", "--workspace-pty"]));
        assert_eq!(args["cwd"], cwd);
        assert!(args.get("input").is_none() && args.get("threadId").is_none());
        assert_eq!(args["processId"], "first");
        assert_eq!(args["tty"], true);
        assert_eq!(args["size"], json!({"rows":15,"cols":81}));
        assert_eq!(
            args["sandboxPolicy"],
            json!({"type":"readOnly","networkAccess":false})
        );
    }
    #[test]
    fn writable_session_is_confined_to_its_explicit_root() {
        let args = launch("/bin/client", "/project", true, "second", (73, 22));
        let p = &args["sandboxPolicy"];
        assert_eq!(p["type"], "workspaceWrite");
        assert_eq!(p["writableRoots"], json!(["/project"]));
        assert_eq!(p["networkAccess"], false);
        assert_eq!(p["excludeSlashTmp"], true);
        assert_eq!(p["excludeTmpdirEnvVar"], true);
        assert_eq!(args["env"]["HISTFILE"], "/dev/null");
    }
    #[test]
    fn only_successful_input_acknowledgements_can_skip_the_task_ui() {
        assert!(Request::Write("a".into()).acknowledgement());
        assert!(Request::Resize("a".into()).acknowledgement());
        assert!(!Request::Run("a".into()).acknowledgement());
        assert!(!Request::Stop("a".into()).acknowledgement());
        assert!(!Action::Start(1).input_only());
        assert!(!Action::Stop(1, "a".into(), false).input_only());
    }
}
