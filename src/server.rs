use crate::Event;
use futures_channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;

const DESKTOP: &str = "/usr/lib/chatgpt/resources/codex";

struct Transport {
    child: Child,
    out: mpsc::Sender<Value>,
}

// Reader and writer threads can outlive a closed connection. Each event
// carries the generation of its own child process, including EOF and stderr.
#[derive(Default)]
pub struct Server {
    transport: Option<Transport>,
    generation: u64,
}

impl Server {
    pub fn connected(&self) -> bool {
        self.transport.is_some()
    }
    pub fn current(&self, generation: u64) -> bool {
        self.connected() && generation == self.generation
    }
    pub fn disconnect(&mut self) {
        self.transport = None;
    }
    pub fn connect(&mut self, events: UnboundedSender<Event>) -> std::io::Result<u64> {
        self.generation += 1;
        let generation = self.generation;
        let bin = std::env::var_os("CODEX_NATIVE_BIN").unwrap_or_else(|| {
            if Path::new(DESKTOP).is_file() {
                DESKTOP.into()
            } else {
                "codex".into()
            }
        });
        let mut child = Command::new(bin)
            .args(["app-server", "--stdio"])
            // Never inherit another desktop client’s persistent remote-host preference.
            .env("CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // The protocol reports only "errored". Surface the one actionable
        // conflict without ever logging the raw line, IDs or websocket URL.
        let stderr = child.stderr.take().unwrap();
        let notices = events.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.contains("Remote app server already online")
                    && line.contains("409")
                    && notices
                        .unbounded_send(Event::RemoteConflict(generation))
                        .is_err()
                {
                    break;
                }
            }
        });
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (out, rx) = mpsc::channel::<Value>();
        let write_errors = events.clone();
        thread::spawn(move || {
            for msg in rx {
                if writeln!(stdin, "{msg}")
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    let _ = write_errors.unbounded_send(Event::Offline(generation));
                    break;
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(msg) = serde_json::from_str::<Value>(&line)
                    && events.unbounded_send(Event::Rpc(generation, msg)).is_err()
                {
                    return;
                }
            }
            let _ = events.unbounded_send(Event::Offline(generation));
        });
        self.transport = Some(Transport { child, out });
        Ok(generation)
    }
    pub fn send(&self, msg: Value) {
        if let Some(t) = &self.transport {
            let _ = t.out.send(msg);
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn hello() -> Value {
    json!({"clientInfo":{"name":"codex_native","title":"Codex Native","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true,"requiredHumanApproval":true}})
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reviewer {
    Automatic,
    Manual,
}

impl Reviewer {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Automatic => "auto_review",
            Self::Manual => "user",
        }
    }
}

pub fn start(cwd: &str, thread: Option<&str>, write: bool, reviewer: Reviewer) -> Value {
    let mut args = json!({"cwd":cwd,"config":{"features.default_mode_request_user_input":true,"features.step_model_switching":true},"sandbox":if write {"workspace-write"} else {"read-only"},
        "approvalPolicy":"on-request","approvalsReviewer":reviewer.wire()});
    if let Some(id) = thread {
        args["threadId"] = json!(id);
        args["excludeTurns"] = json!(true);
    }
    args
}

pub fn steer(thread: &str, turn: &str, text: &str) -> Value {
    json!({"threadId":thread,"expectedTurnId":turn,"input":[{"type":"text","text":text,"text_elements":[]}]})
}

pub fn turn(
    id: &str,
    prompt: &str,
    model: Option<&str>,
    effort: Option<&str>,
    reviewer: Reviewer,
) -> Value {
    let mut args = json!({"threadId":id,"approvalPolicy":"on-request","approvalsReviewer":reviewer.wire(),"input":[{"type":"text","text":prompt,"text_elements":[]}]});
    if let Some(m) = model {
        args["model"] = json!(m);
    }
    if let Some(e) = effort {
        args["effort"] = json!(e);
    }
    args
}

// The app-server records application context separately from user input.
// Supplying it here keeps the configured developer instructions, AGENTS.md,
// plan preset and the backend's model-specific base instructions intact.
pub fn apply_app_context(args: &mut Value, projectless: bool) {
    // Keep host instructions static. Never interpolate workspace paths,
    // message contents, branch names or attachment names as instructions.
    const DESKTOP: &str = "## Codex Native desktop\nUse Markdown links for URLs. Link local files by absolute path so the desktop preview can open them. For local images, audio and video use Markdown image syntax with an absolute path. Prefer available local media or media supplied by tools. Respect display restrictions and do not download remote media to work around them.";
    const PROJECTLESS: &str = "### Projectless chat\nThe working directory is generated automatically. Its name says nothing about the user's language or preferences. Answer in chat when a file would add little. Put temporary files and scripts under work/ and completed deliverables under outputs/ in this workspace. Link only finished deliverables from outputs/ in your final answer. Write directly in the home directory only if explicitly requested.";
    let mut parts = json!({"codex-native.desktop":{"kind":"application","value":DESKTOP}});
    if projectless {
        parts["codex-native.projectless"] = json!({"kind":"application","value":PROJECTLESS});
    }
    args["additionalContext"] = parts;
}

pub fn history(id: &str, cursor: &Value) -> Value {
    json!({"threadId":id,"cursor":cursor,"sortDirection":"desc","limit":10,"itemsView":"full"})
}

// Resuming a thread may return an already-loaded configuration. Check it
// before sending user text so the mode displayed in GTK remains truthful.
pub fn check_session(r: &Value, write: bool, reviewer: Reviewer) -> Result<(), &'static str> {
    let expected = if write { "workspaceWrite" } else { "readOnly" };
    if r["sandbox"]["type"] != expected {
        return Err("Codex returned a different sandbox. Message kept in the editor.");
    }
    if r["approvalPolicy"] != "on-request" || r["approvalsReviewer"] != reviewer.wire() {
        return Err(match reviewer {
            Reviewer::Automatic => {
                "Codex did not confirm auto review. Select Ask me to send with manual approvals."
            }
            Reviewer::Manual => {
                "Codex did not confirm manual approvals. Message kept in the editor."
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_context_preserves_input_and_has_no_project_paths() {
        for automatic in [false, true] {
            let mut args = turn("id", "literal user message", None, None, Reviewer::Manual);
            let before = args.clone();
            apply_app_context(&mut args, automatic);
            let data = args
                .as_object_mut()
                .unwrap()
                .remove("additionalContext")
                .unwrap();
            assert_eq!(args, before);
            assert_eq!(data["codex-native.desktop"]["kind"], "application");
            assert_eq!(data.get("codex-native.projectless").is_some(), automatic);
            assert_eq!(data.to_string().contains("outputs/"), automatic);
            assert!(!data.to_string().contains("literal user message"));
        }
    }

    #[test]
    fn preserves_project_instructions_and_limits_permissions() {
        let args = start("/project", None, false, Reviewer::Manual);
        assert!(
            args.get("developerInstructions").is_none() && args.get("baseInstructions").is_none()
        );
        assert_eq!(args["sandbox"], "read-only");
        assert_eq!(args["approvalsReviewer"], "user");
        assert_eq!(args["approvalPolicy"], "on-request");
        assert_eq!(
            start("/project", Some("t"), true, Reviewer::Manual)["excludeTurns"],
            true
        );
    }
    #[test]
    fn rejects_different_session_permissions() {
        let mut v = json!({"sandbox":{"type":"readOnly"},"approvalPolicy":"on-request","approvalsReviewer":"user"});
        assert!(check_session(&v, false, Reviewer::Manual).is_ok());
        assert!(check_session(&v, true, Reviewer::Manual).is_err());
        v["sandbox"]["type"] = json!("dangerFullAccess");
        assert!(check_session(&v, false, Reviewer::Manual).is_err());
    }
    #[test]
    fn auto_review_routes_but_does_not_grant_permissions() {
        for id in [Some("thread"), None] {
            let args = start("/project", id, false, Reviewer::Automatic);
            assert_eq!(args["approvalPolicy"], "on-request");
            assert_eq!(args["approvalsReviewer"], "auto_review");
            assert_eq!(args["sandbox"], "read-only");
        }
        let v = json!({"sandbox":{"type":"readOnly"},"approvalPolicy":"on-request","approvalsReviewer":"auto_review"});
        assert!(check_session(&v, false, Reviewer::Automatic).is_ok());
        assert!(check_session(&v, false, Reviewer::Manual).is_err());
        assert_eq!(
            turn("t", "question", None, None, Reviewer::Manual)["approvalsReviewer"],
            "user"
        );
        assert_eq!(
            turn("t", "question", None, None, Reviewer::Automatic)["approvalsReviewer"],
            "auto_review"
        );
    }
    #[test]
    fn user_text_round_trips_verbatim() {
        let msg = turn("t", "zażółć\n\n`rust`", None, None, Reviewer::Automatic);
        assert_eq!(msg["input"][0]["text"], "zażółć\n\n`rust`");
        assert!(msg.get("model").is_none());
    }
}
