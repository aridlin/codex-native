//! The paired client edits the same per-chat queue as the desktop. Polls
//! carry a revision only. Fetch bounded pages of text on explicit request.
use super::*;
type Result<T> = std::result::Result<T, &'static str>;
const PAGE: usize = 6;
const MAX_TEXT: usize = 64 * 1024;
const STALE: &str = "The queue or turn changed. Reload before trying again.";

fn checked_text(req: &Value, attached: bool) -> Result<&str> {
    req["text"]
        .as_str()
        .filter(|s| {
            s.len() <= MAX_TEXT
                && !s.contains('\0')
                && (attached || !s.trim().is_empty())
                && commands::parse(s).is_none()
        })
        .ok_or("Use plain text up to 64 KiB. Keep a message or an attachment.")
}

impl Queue {
    fn stamp(&self) -> String {
        // IDs are never reused in the same page. Include the first one so
        // deleting the entire queue and creating another invalidates a view.
        format!("{}-{}", self.jobs[0].id, self.revision)
    }
    fn locate(&self, req: &Value) -> Result<usize> {
        let id = req["job"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(STALE)?;
        self.jobs.iter().position(|d| d.id == id).ok_or(STALE)
    }
}

fn rows(q: Option<&Queue>, offset: usize) -> (usize, Value) {
    let Some(q) = q else { return (0, json!([])) };
    let first = offset.min(q.jobs.len() - 1) / PAGE * PAGE;
    let list=q.jobs.iter().skip(first).take(PAGE).map(|d|{
        let long=d.text.len()>MAX_TEXT;
        let text=if long {d.text.chars().take(500).collect::<String>()} else {d.text.clone()};
        let labels=d.labels.iter().take(12).map(|s|s.chars().take(128).collect::<String>()).collect::<Vec<_>>();
        json!({"id":d.id.to_string(),"text":text,"files":labels,"fileCount":d.labels.len(),"long":long})
    }).collect();
    (first, Value::Array(list))
}

impl Client {
    pub(crate) fn phone_queue_info(&self) -> Value {
        let c = &self.active;
        let Some(id) = c.id.as_deref() else {
            return Value::Null;
        };
        let flow = &c.flow;
        let locked = flow.editing.is_some()
            || flow.launch.is_some()
            || flow.sending()
            || flow.manager.is_some()
            || !self.ready
            || c.incoming
            || c.handoff.is_some()
            || c.retrying.is_some()
            || !(matches!(c.phase, Phase::Idle) || self.flow_busy());
        let run = self.flow_busy();
        let start = c.phase == Phase::Idle
            && !self.blocked()
            && !c.goal.active()
            && !c.goal.busy()
            && !c.goal.checking()
            && c.proposal.is_none()
            && !self.branching_current();
        json!({"count":flow.count(id),"revision":flow.queue(id).map(Queue::stamp).unwrap_or_default(),
            "thread":id,"turn":c.turn.as_deref().unwrap_or_default(),"armed":flow.armed(id),
            "locked":locked,"pause":run,"resume":run && !self.blocked(),"start":start,
            "steer": self.can_message_turn() && self.ui.questions.count()==0 && c.reviews.counts().0==0})
    }

    pub(crate) fn phone_followups(&mut self, req: &Value) -> Result<Value> {
        let id = self
            .active
            .id
            .clone()
            .ok_or("Open a Codex conversation first.")?;
        let action = req["action"].as_str().ok_or(STALE)?;
        let mut offset = req["offset"].as_u64().unwrap_or_default() as usize;
        let mut note = "";
        if action != "list" {
            let info = self.phone_queue_info();
            if req["expected"] != info {
                return Err(STALE);
            }
            if info["locked"] != false {
                return Err("Wait for delivery or close the laptop queue editor.");
            }
            let q = self.active.flow.queue(&id);
            match action {
                "add" if info["armed"] == false => {
                    let text = checked_text(req, false)?;
                    if !self
                        .active
                        .flow
                        .room(self.other_queue_bytes().saturating_add(text.len()), None)
                    {
                        return Err(FULL);
                    }
                    self.serial += 1;
                    offset = self.active.flow.count(&id);
                    self.active.flow.enqueue(
                        id.clone(),
                        Draft::plain(self.serial, text.to_owned(), false),
                    );
                    self.active.flow.pause();
                }
                "pause" if q.is_some() && info["armed"] == true && info["pause"] == true => {
                    self.active.flow.pause()
                }
                "resume" if q.is_some() && info["armed"] == false && info["resume"] == true => {
                    self.active.flow.armed = Some(id.clone());
                }
                _ => {
                    let q = q.ok_or(STALE)?;
                    let i = q.locate(req)?;
                    let d = &q.jobs[i];
                    let key = d.id;
                    offset = i;
                    match action {
                        "edit" if d.text.len() <= MAX_TEXT => {
                            let text = checked_text(req, !d.labels.is_empty())?;
                            let size = d.size() - d.text.len() + text.len();
                            if !self
                                .active
                                .flow
                                .room(self.other_queue_bytes().saturating_add(size), Some(key))
                            {
                                return Err(FULL);
                            }
                            self.active
                                .flow
                                .queues
                                .get_mut(&id)
                                .ok_or(STALE)?
                                .edit(i, text.to_owned());
                        }
                        "remove" => {
                            self.active.flow.dequeue(&id, key).ok_or(STALE)?;
                        }
                        "earlier" | "later" => {
                            let delta = if action == "earlier" { -1 } else { 1 };
                            offset = i
                                .checked_add_signed(delta)
                                .filter(|n| *n < q.jobs.len())
                                .ok_or(STALE)?;
                            let q = self.active.flow.queues.get_mut(&id).ok_or(STALE)?;
                            q.index = i;
                            q.select(delta, true);
                        }
                        "start" | "one" if info["start"] == true && d.text.len() <= MAX_TEXT => {
                            if !d.valid() {
                                return Err(CHANGED);
                            }
                            self.flow_start(key, action == "start");
                            if self.active.flow.launch != Some(key) {
                                return Err("Could not start. Check the laptop and chat folder.");
                            }
                            note = "Start requested. Check the chat for delivery.";
                        }
                        "steer" if info["steer"] == true && d.text.len() <= MAX_TEXT => {
                            if !d.valid() {
                                return Err(CHANGED);
                            }
                            let turn = self.active.turn.clone().ok_or(STALE)?;
                            self.active.flow.queues.get_mut(&id).ok_or(STALE)?.index = i;
                            self.deliver_job(id.clone(), turn, key);
                            if self.active.flow.queued_steer.is_none() {
                                return Err("Could not steer. Check the laptop.");
                            }
                            note = "Steer requested. Check the chat for delivery.";
                        }
                        _ => return Err(STALE),
                    }
                }
            }
        }
        let (first, jobs) = rows(self.active.flow.queue(&id), offset);
        Ok(
            json!({"queuePage":{"info":self.phone_queue_info(),"first":first,"jobs":jobs,"note":note}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_queue_rejects_stale_jobs_and_tracks_all_content_changes() {
        let mut s = State::default();
        for n in 1..4 {
            s.enqueue("a".into(), Draft::plain(n, "hold".into(), false));
        }
        let q = s.queues.get_mut("a").unwrap();
        let old = q.stamp();
        q.select(-1, false);
        assert_eq!(old, q.stamp());
        q.select(1, true);
        assert_ne!(old, q.stamp());
        let moved = q.stamp();
        assert_eq!(q.locate(&json!({"job":"2"})), Ok(2));
        q.edit(2, "new".into());
        assert_ne!(moved, q.stamp());
        let edited = q.stamp();
        q.remove(2);
        assert_ne!(edited, q.stamp());
        assert!(q.locate(&json!({"job":"2"})).is_err());
        let before = q.stamp();
        s.enqueue("a".into(), Draft::plain(4, "last".into(), false));
        assert_ne!(before, s.queue("a").unwrap().stamp());
    }
    #[test]
    fn phone_queue_pages_are_bounded_and_exclude_file_data() {
        let mut s = State::default();
        for n in 1..=8 {
            let mut d = Draft::plain(n, "ą".repeat(MAX_TEXT), false);
            d.files[0]["text"] = json!("PRIVATE");
            d.labels.push("notes.md".into());
            s.enqueue("a".into(), d);
        }
        let q = s.queue("a");
        let (at, list) = rows(q, usize::MAX);
        assert_eq!(at, PAGE);
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["id"], "7");
        assert_eq!(list[0]["long"], true);
        assert_eq!(list[0]["files"][0], "notes.md");
        assert!(!list.to_string().contains("PRIVATE"));
        assert_eq!(rows(q, 0).1.as_array().unwrap().len(), PAGE);
        assert_eq!(rows(None, 0).1, json!([]));
    }
    #[test]
    fn phone_queue_editor_accepts_only_valid_plain_text() {
        for text in [" ", "/plan", "x\0y", &"ą".repeat(MAX_TEXT)] {
            assert!(checked_text(&json!({"text":text}), false).is_err());
        }
        assert!(checked_text(&json!({"text":""}), true).is_ok());
        assert!(checked_text(&json!({"text":"Next step"}), false).is_ok());
    }
}
