use super::{Error, Message, id, sse};
use serde_json::Value;
use std::io::BufRead;

#[derive(Default)]
struct State {
    conversation: Option<String>,
    current: Option<Message>,
    append: bool,
    changed: bool,
    delivered: bool,
    done: bool,
}

impl State {
    fn bind(&mut self, v: &Value) -> Result<(), Error> {
        if let Some(raw) = v.get("conversation_id") {
            let name = raw.as_str().filter(|s| id(s)).ok_or(Error::InvalidData)?;
            if self
                .conversation
                .as_deref()
                .is_some_and(|expected| expected != name)
            {
                return Err(Error::WrongConversation);
            }
            if self.conversation.is_none() {
                self.conversation = Some(name.into())
            }
        }
        Ok(())
    }
    fn snapshot(
        &mut self,
        raw: &Value,
        send: &mut impl FnMut(&Message) -> bool,
    ) -> Result<(), Error> {
        self.append = false;
        let next = Message::parse(raw)?.filter(|m| m.role == "assistant");
        if next == self.current {
            return Ok(());
        }
        self.current = next;
        self.emit(send)
    }
    fn emit(&mut self, send: &mut impl FnMut(&Message) -> bool) -> Result<(), Error> {
        if let Some(m) = &self.current
            && !m.text.is_empty()
        {
            if !send(m) {
                return Err(Error::Cancelled);
            }
            self.delivered = true;
        }
        Ok(())
    }
    fn frame(
        &mut self,
        event: &str,
        data: &str,
        send: &mut impl FnMut(&Message) -> bool,
    ) -> Result<(), Error> {
        if event == "error" {
            return Err(Error::Remote);
        }
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        if data.is_empty() || matches!(event, "ping" | "delta_encoding") {
            return Ok(());
        }
        let v: Value = serde_json::from_str(data).map_err(|_| Error::InvalidData)?;
        if !v.is_object() {
            return Err(Error::InvalidData);
        }
        if !v["error"].is_null() || v["type"] == "error" {
            return Err(Error::Remote);
        }
        self.bind(&v)?;
        if v["type"] == "conversation-turn-complete" {
            self.bind(&v["payload"])?;
            self.done = true;
            return Ok(());
        }
        if let Some(message) = v.get("message") {
            return self.snapshot(message, send);
        }
        if let Some(message) = v["v"].get("message") {
            self.bind(&v["v"])?;
            return self.snapshot(message, send);
        }
        if event == "delta" || v.get("p").is_some() || v.get("o").is_some() {
            if v["o"] == "patch" {
                for patch in v["v"].as_array().ok_or(Error::InvalidData)? {
                    self.patch(patch)?;
                }
            } else {
                self.patch(&v)?;
            }
            return self.emit_if_changed(send);
        }
        Ok(())
    }
    fn patch(&mut self, v: &Value) -> Result<(), Error> {
        // Only accept the visible text part of the current assistant message.
        // Never apply arbitrary paths to stored messages or other chats.
        let op = v["o"].as_str();
        let pointer = v["p"].as_str();
        let continuation = self.append && op.is_none() && pointer.is_none();
        let part = pointer == Some("/message/content/parts/0");
        self.append = continuation || part && op == Some("append");
        if !(self.append || part && op == Some("replace")) {
            return Ok(());
        }
        let Some(m) = self.current.as_mut() else {
            return Ok(());
        };
        let text = v["v"].as_str().ok_or(Error::InvalidData)?;
        if !self.append {
            m.text.clear()
        }
        if m.text.len().saturating_add(text.len()) > 4 * 1024 * 1024 {
            return Err(Error::Oversize);
        }
        m.text.push_str(text);
        self.changed = true;
        Ok(())
    }
    fn emit_if_changed(&mut self, send: &mut impl FnMut(&Message) -> bool) -> Result<(), Error> {
        if std::mem::take(&mut self.changed) {
            self.emit(send)?
        }
        Ok(())
    }
}

pub(super) fn read(
    r: impl BufRead,
    expected: Option<&str>,
    mut send: impl FnMut(&Message) -> bool,
) -> Result<String, Error> {
    let mut state = State {
        conversation: expected.map(str::to_owned),
        ..Default::default()
    };
    let mut result = Ok(());
    sse::read(r, |event, data| {
        result = state.frame(event, data, &mut send);
        Ok(result.is_ok() && !state.done)
    })
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            Error::InvalidData
        } else {
            Error::Network
        }
    })?;
    result?;
    if state.done && state.delivered {
        state.conversation.ok_or(Error::Incomplete)
    } else {
        Err(Error::Incomplete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const START: &str = "data: {\"conversation_id\":\"a\",\"message\":{\"id\":\"id\",\"author\":{\"role\":\"assistant\"},\"content\":{\"content_type\":\"text\",\"parts\":[\"A\"]}}}\n\n";
    #[test]
    fn waits_for_complete_marker_and_honors_cancel() {
        assert_eq!(
            read(START.as_bytes(), None, |_| true),
            Err(Error::Incomplete)
        );
        assert_eq!(
            read(START.as_bytes(), None, |_| false),
            Err(Error::Cancelled)
        );
        assert_eq!(
            read(START.as_bytes(), Some("b"), |_| panic!()),
            Err(Error::WrongConversation)
        );
        let input = format!("{START}data: {{\"conversation_id\":\"b\"}}\n\n");
        assert_eq!(
            read(input.as_bytes(), None, |_| true),
            Err(Error::WrongConversation)
        );
    }
    #[test]
    fn compact_deltas_never_continue_a_metadata_field() {
        let input = format!(
            "{START}{}",
            r#"event: delta
data: {"p":"/message/content/parts/0","o":"append","v":"B"}

event: delta
data: {"v":"C"}

event: delta
data: {"p":"/message/metadata/debug","o":"append","v":"hidden"}

event: delta
data: {"v":"hidden"}

event: delta
data: {"o":"patch","v":[{"p":"/message/content/parts/0","o":"replace","v":"final"}]}

data: [DONE]

"#
        );
        let mut got = Vec::new();
        read(input.as_bytes(), None, |m| {
            got.push(m.text.clone());
            true
        })
        .unwrap();
        assert_eq!(got, ["A", "AB", "ABC", "final"]);
    }
}
