// This client only accepts UI events. It is not registered as a Codex tool.
// Browser actions and credentials stay separate from the local agent.
use crate::{
    Event, Sender,
    attachments::upload::{self, Upload},
    emit,
};
pub mod native;
struct Job {
    page: u64,
    id: u64,
    op: Action,
    args: Value,
    files: Vec<Upload>,
}
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc,
};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Connect,
    Offline,
    List,
    Window(bool),
    Open,
    Read,
    Send,
}
pub enum Input {
    Switch(bool),
    Native(Box<native::Reply>),
    Plan,
    DeleteLocal,
    PlanModel,
    PlanProfile,
    Partial,
    DiscardPartial(u64),
    Connect,
    Refresh,
    Window,
    Offline,
    Disconnect,
    External,
    Choose,
    Forget,
    Import(std::path::PathBuf),
    Poll(u64),
    Newer(u64),
}
#[derive(Default)]
pub struct Web {
    pub active: bool,
    pub id: Option<String>,
    pub signed: bool,
    pub hidden: bool,
    pub switchable: bool,
    pub loaded: bool,
    pub parent: Option<String>,
    pub streaming: Option<native::Stream>,
    pub partial: Option<native::Partial>,
    pub plan_choice: std::cell::RefCell<Option<(u64, native::Preference)>>,
    pub busy: bool,
    pub serial: u64,
    pub pending: Option<Action>,
    pub window: usize,
    pub window_end: Option<usize>,
    pipe: Option<mpsc::Sender<Job>>,
}
impl Web {
    pub fn started(&self) -> bool {
        self.pipe.is_some()
    }
    pub fn holding(&self) -> bool {
        matches!(
            self.pending,
            Some(Action::Connect | Action::Window(_) | Action::Send | Action::Offline)
        )
    }
    pub fn clear(&mut self) {
        self.serial += 1;
        self.pending = None;
        self.id = None;
        self.busy = false;
        self.loaded = false;
        self.parent = None;
        self.streaming = None;
        self.partial = None;
        self.plan_choice.take();
        self.window = 32;
        self.window_end = None;
    }
    pub fn disconnect(&mut self) {
        self.pipe = None;
        self.hidden = false;
        self.switchable = false;
        self.signed = false;
        self.loaded = false;
        self.parent = None;
        self.streaming = None;
        self.partial = None;
        self.plan_choice.take();
        self.busy = false;
        self.pending = None;
        self.serial += 1;
    }
    pub fn run(&mut self, op: Action, text: &str, tx: &Sender) {
        self.dispatch(op, text, Vec::new(), tx);
    }
    pub fn submit(&mut self, text: &str, files: Vec<Upload>, tx: &Sender) {
        if self.active && self.signed && !self.busy && (self.id.is_none() || self.loaded) {
            self.dispatch(Action::Send, text, files, tx);
        }
    }
    fn dispatch(&mut self, op: Action, text: &str, files: Vec<Upload>, tx: &Sender) {
        if self.pending.is_some() {
            return;
        }
        if op == Action::Connect && self.pipe.is_none() {
            self.pipe = Some(worker(tx.clone()));
        }
        let Some(pipe) = &self.pipe else {
            return;
        };
        let id = self.id.as_deref().unwrap_or("");
        let args = match op {
            Action::Connect => json!({"action":"connect"}),
            Action::Offline => json!({"action":"close"}),
            Action::Window(hidden) => json!({"action":"window","id":id,"hidden":hidden}),
            Action::List => json!({"action":"list"}),
            Action::Read => json!({"action":"read","id":id}),
            Action::Open => json!({"action":"open","id":id}),
            Action::Send => json!({"action":"send","id":id,"text":text}),
        };
        self.serial += 1;
        self.pending = Some(op);
        if pipe
            .send(Job {
                page: tx.page,
                id: self.serial,
                op,
                args,
                files,
            })
            .is_err()
        {
            emit(tx, Event::Web(self.serial, op, broken()));
        }
    }
}
fn broken() -> Value {
    json!({"ok":false,"disconnected":true,"error":"ChatGPT window closed. Reconnect or open ChatGPT in your browser."})
}
fn worker(tx: Sender) -> mpsc::Sender<Job> {
    let (pipe, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        let node = if std::path::Path::new("/usr/lib/chatgpt/resources/node").is_file() {
            "/usr/lib/chatgpt/resources/node"
        } else {
            "/usr/bin/node"
        };
        let mut cmd = Command::new(node);
        cmd.current_dir("/")
            .env_clear()
            .args(["-e", include_str!("chat_web.cjs")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in [
            "DISPLAY",
            "XAUTHORITY",
            "GDK_BACKEND",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "LANG",
            "HOME",
            "TMPDIR",
            "PLAYWRIGHT_BROWSERS_PATH",
            "DBUS_SESSION_BUS_ADDRESS",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("PATH", "/usr/bin:/bin");
        let Ok(mut child) = cmd.spawn() else {
            if let Ok(Job { page, id, op, .. }) = rx.recv() {
                emit(&tx.for_page(page), Event::Web(id, op, broken()));
            }
            return;
        };
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        for Job {
            page,
            id,
            op,
            mut args,
            files,
        } in rx
        {
            let tx = tx.for_page(page);
            if !files.is_empty() {
                match upload::encode(files) {
                    Ok(files) => args["files"] = Value::Array(files),
                    Err(error) => {
                        emit(&tx, Event::Web(id, op, json!({"ok":false,"error":error})));
                        continue;
                    }
                }
            }
            if tx.is_closed() {
                break;
            }
            let reply = writeln!(input, "{args}")
                .and_then(|_| input.flush())
                .ok()
                .and_then(|_| output.next()?.ok())
                .and_then(|s| serde_json::from_str::<Value>(&s).ok());
            let failed = reply.is_none();
            emit(&tx, Event::Web(id, op, reply.unwrap_or_else(broken)));
            if failed {
                break;
            }
        }
        drop(input);
        let _ = child.wait();
    });
    pipe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_browser_holds_the_chat_and_never_queues_a_send() {
        let (pipe, jobs) = mpsc::channel();
        let (channel, _events) = futures_channel::mpsc::unbounded();
        let tx = Sender { channel, page: 0 };
        let mut web = Web {
            active: true,
            signed: true,
            switchable: true,
            id: Some("selected".into()),
            loaded: true,
            pipe: Some(pipe),
            ..Web::default()
        };
        web.run(Action::Window(true), "", &tx);
        assert!(web.holding());
        let job = jobs.try_recv().unwrap();
        assert_eq!(
            job.args,
            json!({"action":"window","id":"selected","hidden":true})
        );
        assert!(job.files.is_empty());
        web.submit("keep this draft", vec![], &tx);
        assert!(jobs.try_recv().is_err());
        web.disconnect();
        assert!(!web.holding() && !web.started());
        assert_ne!(web.serial, job.id);
    }

    #[test]
    fn hidden_browser_belongs_to_the_connection_and_not_one_chat() {
        let mut web = Web {
            hidden: true,
            switchable: true,
            signed: true,
            id: Some("previous".into()),
            ..Web::default()
        };
        web.clear();
        assert!(web.hidden && web.signed && web.switchable);
        assert!(web.id.is_none());
        web.disconnect();
        assert!(!web.hidden && !web.signed && !web.switchable);
    }
}
