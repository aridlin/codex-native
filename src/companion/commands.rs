//! Small, explicit phone actions. The phone never supplies an RPC, project
//! path, tool definition, approval payload or sandbox setting.
use crate::{Client, Conversation, Event, Phase, flow, inbox, reviews, transcript::string, ui};
use base64::{Engine, engine::general_purpose::STANDARD};
use gtk::{glib, prelude::*};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(crate) struct Messages {
    lines: VecDeque<(bool, String, String)>,
}
impl Messages {
    fn push(&mut self, mine: bool, id: &str, text: &str) {
        self.lines
            .push_back((mine, id.to_owned(), text.chars().take(32768).collect()));
        while self.lines.len() > 80
            || self.lines.iter().map(|(_, _, s)| s.len()).sum::<usize>() > 256 * 1024
        {
            self.lines.pop_front();
        }
    }
    pub fn user(&mut self, s: &str) {
        self.push(true, "", s)
    }
    pub fn reply(&mut self, id: &str, s: &str, delta: bool) {
        if let Some((false, last, text)) = self.lines.back_mut()
            && last == id
            && !id.is_empty()
        {
            if !delta && !s.is_empty() {
                text.clear()
            }
            if text.len() < 32768 {
                text.extend(s.chars().take(32768 - text.len()))
            }
        } else if !s.is_empty() {
            self.push(false, id, s)
        }
    }
    pub fn list(&self) -> Value {
        Value::Array(
            self.lines
                .iter()
                .map(|(mine, _, text)| json!({"user":mine,"text":text}))
                .collect(),
        )
    }
}

fn file_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 180
        && !s.starts_with('.')
        && !s.contains(['/', '\\'])
        && !s.chars().any(char::is_control)
}
fn upload(request: &Value) -> Result<Option<PathBuf>> {
    let encoded = string(&request["data"]);
    if encoded.is_empty() {
        return Ok(None);
    }
    let name = string(&request["name"]);
    if !file_name(name) || encoded.len() > 8 * 1024 * 1024 {
        return Err("Invalid filename or file larger than 6 MiB");
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| "Invalid file data")?;
    let dir = glib::user_data_dir()
        .join("codex-native/phone-files")
        .join(glib::uuid_string_random().as_str());
    let path = dir.join(name);
    let fail = "Unable to save the attachment";
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|_| fail)?;
    fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|_| fail)?;
    Ok(Some(path))
}

impl Client {
    fn phone_pages(&self) -> impl Iterator<Item = (&Conversation, &ui::Page)> {
        std::iter::once((&self.active, &self.ui.page, &self.web))
            .chain(self.other_draft_pages())
            .filter(|(_, _, web)| !web.active)
            .map(|(t, p, _)| (t, p))
    }
    fn phone_list(&self) -> Value {
        let mut chats = Vec::new();
        let mut seen = HashSet::new();
        for (c, p) in self.phone_pages() {
            if let Some(id) = &c.id
                && seen.insert(id.as_str())
            {
                chats.push(json!({"id":id,"name":p.title.text().as_str(),"badge":c.badge(p)}))
            }
        }
        for r in self.inbox.codex_rows().take(100) {
            let id = string(&r["id"]);
            if inbox::valid_id(id) && seen.insert(id) {
                chats.push(json!({"id":id,"name":inbox::full_name(r)}))
            }
        }
        json!({"chats":chats})
    }
    pub(super) fn phone_request(&mut self, req: &Value) -> Result<Value> {
        let page = string(&req["page"]);
        match string(&req["op"]) {
            "state" if page.is_empty() => return Ok(self.phone_list()),
            "new" => {
                if self.other_pages().count() >= 40 {
                    return Err("Close a tab on your laptop first");
                }
                return Ok(json!({"open":self.phone_tab(None)}));
            }
            "open" => {
                let id = string(&req["id"]);
                if let Some((task, _)) = self
                    .phone_pages()
                    .find(|(t, _)| t.id.as_deref() == Some(id))
                {
                    return Ok(json!({"open":task.phone_id}));
                }
                let row = self
                    .inbox
                    .codex_rows()
                    .find(|r| !inbox::web(r) && r["id"] == id && inbox::valid_id(id))
                    .cloned()
                    .ok_or("Conversation unavailable")?;
                if self.other_pages().count() >= 40 {
                    return Err("Close a tab on your laptop first");
                }
                return Ok(json!({"open":self.phone_tab(Some(row))}));
            }
            _ => {}
        }
        let key = self
            .phone_pages()
            .find(|(c, _)| c.phone_id == page)
            .map(|(c, _)| c.tx.page)
            .ok_or("The desktop tab has changed")?;
        if self.active.tx.page == key {
            return self.phone_command(req);
        }
        let mut out = Err("The desktop tab closed");
        self.with_hidden(key, |c| {
            out = c.phone_command(req);
            if req["op"] != "state" {
                c.sync()
            }
        });
        out
    }

    fn phone_command(&mut self, req: &Value) -> Result<Value> {
        let c = &self.active;
        let op = string(&req["op"]);
        let same_turn = c.phase == Phase::Running
            && c.turn.is_some()
            && c.turn.as_deref() == req["turn"].as_str();
        match op {
            "state" => {
                let phase = match c.phase {
                    Phase::Idle => "IDLE",
                    Phase::Running => "RUNNING",
                    Phase::Loading => "LOADING",
                    Phase::Stopping => "STOPPING",
                    Phase::Starting => "STARTING",
                };
                let model = self
                    .model()
                    .and_then(|m| m["displayName"].as_str())
                    .unwrap_or("DEFAULT");
                return Ok(
                    json!({"name":self.ui.title.text().as_str(),"phase":phase,"model":model,"messages":c.log.phone_messages(),"files":c.log.phone_files(),"queued":c.id.as_ref().is_some_and(|id|c.flow.queued(id)),"turn":c.turn.as_deref().unwrap_or(""),"review":c.reviews.phone_review(),"question":self.ui.questions.phone_question()}),
                );
            }
            "download" => {
                let (name, bytes) = c
                    .log
                    .phone_download(string(&req["file"]))
                    .ok_or("File unavailable or over 6 MiB")?;
                return Ok(json!({"name":name,"file":STANDARD.encode(bytes)}));
            }
            "stop" if same_turn => self.interrupt(),
            "answer" if c.phase == Phase::Running => {
                let (id, answers) = self
                    .ui
                    .questions
                    .phone_answer(req)
                    .ok_or("Question changed or expired")?;
                self.event(Event::Answer(id, answers))
            }
            "review" => {
                let review = c.reviews.phone_review().ok_or("Review expired")?;
                if review["ref"] != req["ref"] {
                    return Err("Review changed");
                }
                let id = string(&review["ref"])
                    .parse()
                    .map_err(|_| "Review expired")?;
                let choice = if req["yes"] == true {
                    reviews::Action::Allow
                } else {
                    reviews::Action::Decline
                };
                self.event(Event::Review(id, choice))
            }
            "send" if c.phase == Phase::Idle => self.phone_submit(req, op)?,
            "steer" | "queue" if same_turn => self.phone_submit(req, op)?,
            _ => return Err("The task changed. Check its current state."),
        }
        Ok(json!({"accepted":true}))
    }
    fn phone_submit(&mut self, req: &Value, op: &str) -> Result<()> {
        if self.blocked() {
            return Err("Desktop usage limit reached");
        }
        if self.active.flow.sending()
            || self.active.proposal.is_some()
            || self.active.incoming
            || !self.ui.attachments.ready()
            || !self.ui.attachments.is_empty()
            || !ui::content(&self.ui.prompt).is_empty()
        {
            return Err("The laptop has an unsent draft or pending action");
        }
        let text = string(&req["text"]);
        if (text.trim().is_empty() && string(&req["data"]).is_empty())
            || text.len() > 64 * 1024
            || text.contains('\0')
            || crate::commands::parse(text).is_some()
        {
            return Err("Send plain text or use the Plan button");
        }
        if let Some(path) = upload(req)?
            && self.ui.attachments.phone_file(&path).is_err()
        {
            let _ = fs::remove_file(path);
            return Err("Could not attach the file");
        }
        self.ui.prompt.buffer().set_text(text);
        if op == "send" {
            self.ui.plan.set_active(req["plan"] == true);
            self.send();
            if self.active.phase == Phase::Idle {
                return Err("Not sent. Check the draft on your laptop.");
            }
        } else {
            self.flow_action(if op == "queue" {
                flow::Action::Queue
            } else {
                flow::Action::Steer
            });
            if !self.active.flow.sending()
                && (!ui::content(&self.ui.prompt).is_empty() || !self.ui.attachments.is_empty())
            {
                return Err("Check the draft on your laptop");
            }
        }
        self.schedule_recovery();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn does_not_accept_directory_components() {
        for name in ["", "..", "/etc/test", "a/../b", "x\\y", "a\nb", ".config"] {
            assert!(!file_name(name))
        }
        assert!(file_name("My file 01.txt"))
    }
    #[test]
    fn bounded_messages_replace_stream_in_place() {
        let mut m = Messages::default();
        for _ in 0..100 {
            m.user("hi")
        }
        m.reply("1", "stream", true);
        m.reply("1", "ed", true);
        assert_eq!(m.list()[79]["text"], "streamed");
        m.reply("1", "complete", false);
        assert_eq!(m.list()[79]["text"], "complete")
    }
}
