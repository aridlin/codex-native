//! Browser-independent conversation transport. The host supplies the service
//! base. No credential discovery, login emulation or browser integration.
mod login;
pub mod plan;
pub use login::Login;
mod sse;
mod stream;
mod transcript;

use serde_json::{Value, json};
use std::io::{BufReader, Read};
use std::time::Duration;
pub use transcript::{Message, Page, Row, Thread};
use ureq::{
    Agent, Body,
    http::{Response, Uri},
};

const MAX_JSON: u64 = 32 * 1024 * 1024;
const MAX_STREAM: u64 = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedFile,
    AttachmentSize,
    AttachmentChanged,
    PlanUnavailable,
    Keyring,
    Busy,
    Expired,
    PlanPermission,
    Login,
    InvalidInput,
    Network,
    Status(u16),
    UnexpectedResponse,
    Oversize,
    InvalidData,
    WrongConversation,
    Incomplete,
    Cancelled,
    Remote,
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never forward server HTML, user text or request URLs to diagnostics.
        match self {
            Self::UnsupportedFile => out.write_str(
                "Unsupported or invalid attachment. Try an image, PDF, document or UTF-8 text.",
            ),
            Self::AttachmentSize => {
                out.write_str("Use up to 10 files, 20 MiB total and 1 MiB of inline text files.")
            }
            Self::AttachmentChanged => {
                out.write_str("A file changed or is unavailable. Reattach it before sending.")
            }
            Self::PlanUnavailable => out.write_str(
                "ChatGPT plan usage is unavailable. Check your plan settings before retrying.",
            ),
            Self::Keyring => out.write_str(
                "Could not access the Linux keyring. Unlock it and retry, or forget this login.",
            ),
            Self::Busy => out.write_str(
                "This sign-in is in use in another window. Close it before trying again.",
            ),
            Self::Expired => {
                out.write_str("Your saved sign-in expired. Sign in again to continue.")
            }
            Self::PlanPermission => out.write_str(
                "ChatGPT plan usage was not granted. Review access in ChatGPT settings.",
            ),
            Self::Status(n) => write!(out, "Chat service returned HTTP {n}"),
            Self::Login => out.write_str("Sign-in could not be verified. Start a fresh login."),
            Self::InvalidInput => out.write_str("Invalid chat address or parameters"),
            Self::Network => {
                out.write_str("Network error. Check the conversation before retrying.")
            }
            Self::UnexpectedResponse => out.write_str("Unexpected chat response format"),
            Self::Oversize => out.write_str("Conversation exceeds the size limit"),
            Self::InvalidData => out.write_str("Malformed conversation data"),
            Self::WrongConversation => out.write_str("Reply belongs to another conversation"),
            Self::Incomplete => out.write_str("Reply interrupted. Check the chat before retrying."),
            Self::Cancelled => out.write_str("Stopped reading the response"),
            Self::Remote => out.write_str("The chat service reported an error"),
        }
    }
}
impl std::error::Error for Error {}

// IDs are opaque and may be used in a single path segment.
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub struct Turn<'a> {
    pub conversation: Option<&'a str>,
    pub parent: &'a str,
    pub id: &'a str,
    pub model: &'a str,
    pub text: &'a str,
}
impl Turn<'_> {
    fn encode(&self) -> Result<Vec<u8>, Error> {
        if !id(self.id)
            || !id(self.parent)
            || self.id == self.parent
            || self.conversation.is_some_and(|s| !id(s))
            || self.model.is_empty()
            || self.model.len() > 160
            || self.model.chars().any(char::is_control)
            || self.text.trim().is_empty()
            || self.text.len() > 1024 * 1024
        {
            return Err(Error::InvalidInput);
        }
        let mut body = json!({
            "action":"next", "parent_message_id":self.parent, "model":self.model,
            "messages":[{"id":self.id,"author":{"role":"user"},
                "content":{"content_type":"text","parts":[self.text]}}]
        });
        if let Some(chat) = self.conversation {
            body["conversation_id"] = json!(chat);
        }
        serde_json::to_vec(&body).map_err(|_| Error::InvalidInput)
    }
}

pub struct Client {
    root: String,
    agent: Agent,
    session: Option<std::sync::Mutex<login::Session>>,
}

impl Client {
    /// HTTPS service base including any API path. Only loopback test servers
    /// may use plaintext. The service cannot redirect conversation contents.
    pub fn new(base: &str) -> Result<Self, Error> {
        let uri: Uri = base.parse().map_err(|_| Error::InvalidInput)?;
        let https = uri.scheme_str() == Some("https");
        let fixture = uri.scheme_str() == Some("http")
            && uri.host() == Some("127.0.0.1")
            && uri.port_u16().is_some();
        if !(https || fixture)
            || uri.host().is_none()
            || uri.query().is_some()
            || base.contains(['@', '#', '\\', '?'])
            || uri.path().split('/').any(|p| matches!(p, "." | ".."))
        {
            return Err(Error::InvalidInput);
        }
        let agent = Agent::config_builder()
            .https_only(https)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_send_body(Some(Duration::from_secs(45)))
            .timeout_recv_response(Some(Duration::from_secs(90)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .timeout_global(Some(Duration::from_secs(900)))
            .user_agent("codex-native-chat/0.1")
            .build()
            .new_agent();
        Ok(Self {
            root: base.trim_end_matches('/').to_owned(),
            agent,
            session: None,
        })
    }
    fn checked(res: Result<Response<Body>, ureq::Error>, kind: &str) -> Result<Body, Error> {
        let res = res.map_err(|_| Error::Network)?;
        if !res.status().is_success() {
            return Err(Error::Status(res.status().as_u16()));
        }
        if !res
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(kind))
        {
            return Err(Error::UnexpectedResponse);
        }
        Ok(res.into_body())
    }
    fn authorization(&self) -> Result<Option<ureq::http::HeaderValue>, Error> {
        self.session
            .as_ref()
            .map(|s| s.lock().map_err(|_| Error::Login)?.header(&self.agent))
            .transpose()
    }
    fn get(&self, path: &str) -> Result<Value, Error> {
        let request = self
            .agent
            .get(format!("{}{path}", self.root))
            .header("Accept", "application/json");
        let request = if let Some(h) = self.authorization()? {
            request.header("Authorization", h)
        } else {
            request
        };
        let mut body = Self::checked(request.call(), "application/json")?;
        let mut data = Vec::new();
        body.as_reader()
            .take(MAX_JSON + 1)
            .read_to_end(&mut data)
            .map_err(|_| Error::Network)?;
        if data.len() as u64 > MAX_JSON {
            return Err(Error::Oversize);
        }
        serde_json::from_slice(&data).map_err(|_| Error::InvalidData)
    }
    pub fn list(&self, offset: u32, limit: u32) -> Result<Page, Error> {
        if !(1..=100).contains(&limit) || offset.checked_add(limit).is_none() {
            return Err(Error::InvalidInput);
        }
        let v = self.get(&format!(
            "/conversations?offset={offset}&limit={limit}&order=updated"
        ))?;
        Page::parse(&v, offset, limit)
    }
    pub fn open(&self, conversation: &str) -> Result<Thread, Error> {
        if !id(conversation) {
            return Err(Error::InvalidInput);
        }
        let v = self.get(&format!("/conversation/{conversation}"))?;
        Thread::parse(&v, conversation)
    }
    /// Returns the conversation ID, including the server-assigned ID for a new chat.
    /// Synchronous streaming interface for a worker thread. Returning false
    /// stops local delivery and does not imply the server cancelled the turn.
    pub fn send(
        &self,
        turn: Turn<'_>,
        receive: impl FnMut(&Message) -> bool,
    ) -> Result<String, Error> {
        let body = turn.encode()?;
        let request = self
            .agent
            .post(format!("{}/f/conversation", self.root))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream");
        let request = if let Some(h) = self.authorization()? {
            request.header("Authorization", h)
        } else {
            request
        };
        let res = request.send(body.as_slice());
        let mut reply = Self::checked(res, "text/event-stream")?;
        stream::read(
            BufReader::new(reply.as_reader().take(MAX_STREAM)),
            turn.conversation,
            receive,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_ambiguous_destinations() {
        for base in [
            "file:///tmp/x",
            "http://example.org",
            "https://user@example.com",
            "https://example.com?x=3",
            "https://example.com#fragment",
            "https://example.org/a/../b",
            "http://127.0.0.1.example.org:80",
        ] {
            assert!(Client::new(base).is_err(), "{base}");
        }
        let client = Client::new("https://example.invalid/chat").unwrap();
        for item in ["", "..", "a/b", "a%2fb", "a?b", "a#b", "a\n"] {
            assert_eq!(client.open(item).unwrap_err(), Error::InvalidInput);
        }
    }
    #[test]
    fn first_turn_has_only_the_authored_message() {
        let t = Turn {
            conversation: None,
            parent: "p1",
            id: "u2",
            model: "auto",
            text: "hello\nworld",
        };
        let body: Value = serde_json::from_slice(&t.encode().unwrap()).unwrap();
        assert!(body.get("conversation_id").is_none());
        assert_eq!(body["messages"][0]["content"]["parts"][0], t.text);
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["messages"][0]["author"]["role"], "user");
    }
}
