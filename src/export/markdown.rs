//! Only selected visible fields are exported. Never dump raw history records.
use crate::{
    code_review, recall,
    transcript::{items, string},
};
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet, ops::Range};

const HEADER: &str = "# Codex conversation\n";
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_BYTES: usize = MAX_FILE - HEADER.len();
const MAX_TURNS: usize = 10_000;
const INVALID: &str = "Incomplete history. Close and try again.";
const TOO_BIG: &str = "Export limit reached (10,000 turns or 8 MiB).";

#[derive(Default)]
pub(super) struct Document {
    // Both sources are newest first. One unit is a Codex turn (including
    // any opt-in tools) or one visible ChatGPT message.
    turns: Vec<Vec<Entry>>,
    web_note: Option<&'static str>,
    ids: HashSet<String>,
    cursors: HashSet<String>,
    reviews: HashSet<String>,
    bytes: usize,
    extra: usize,
    omit_tools: bool,
    messages: usize,
}

struct Entry {
    text: String,
    tool: bool,
}

fn fence(s: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for byte in s.bytes() {
        run = if byte == b'`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    // Keep literal input and output out of the surrounding Markdown even
    // when the user pasted a code block or a command printed backticks.
    let delimiter = "`".repeat((longest + 1).max(3));
    let end = if s.ends_with('\n') { "" } else { "\n" };
    format!("{delimiter}text\n{s}{end}{delimiter}")
}

const OMITTED: &str = "[Attachments omitted]";

// Unlike prompt recall, an export can keep visible text after an inline
// placeholder. Byte offsets must be checked against the original UTF-8 bytes.
// If a range is ambiguous, drop the entire piece rather than expose its body.
fn redact(piece: &Value, text: &str) -> Option<String> {
    let mut ranges = Vec::new();
    for key in ["text_elements", "textElements"] {
        let Some(spans) = piece.get(key) else {
            continue;
        };
        for span in spans.as_array()? {
            let range = span.get("byteRange").or_else(|| span.get("byte_range"))?;
            let start = usize::try_from(range["start"].as_u64()?).ok()?;
            let end = usize::try_from(range["end"].as_u64()?).ok()?;
            if start >= end || text.get(start..end).is_none() {
                return None;
            }
            ranges.push((start, end));
        }
    }
    // Older native messages append one or more JSON records. Even a
    // truncated record or a missing text element must never expose the tail.
    let mut at = 0;
    while let Some(offset) = text[at..].find("<codex-file>") {
        let start = at + offset;
        let data = start + "<codex-file>".len();
        let end = text[data..]
            .find("\n</codex-file>")
            .and_then(|n| {
                let record = serde_json::from_str::<Value>(&text[data..data + n]).ok()?;
                (record["localPath"].is_string() || record["text"].is_string())
                    .then_some(data + n + "\n</codex-file>".len())
            })
            .unwrap_or(text.len());
        ranges.push((start, end));
        at = end;
    }
    if text
        .trim_start()
        .starts_with("# Files mentioned by the user:")
    {
        let end = text
            .find("\n## My request:")
            .map_or(text.len(), |i| i + "\n## My request:".len());
        ranges.push((0, end));
    }
    ranges.sort_unstable();
    let mut result = String::new();
    let mut at = 0;
    for (start, end) in ranges {
        if at == 0 || start > at {
            result.push_str(&text[at..start]);
            result.push_str(OMITTED);
        }
        at = at.max(end);
    }
    result.push_str(&text[at..]);
    Some(result)
}

fn user_text(content: &Value) -> String {
    let mut parts = Vec::new();
    let mut files = false;
    for piece in items(content).iter().filter(|p| recall::visible(p)) {
        if piece["type"] != "text" {
            files = true;
            continue;
        }
        let text = string(&piece["text"]);
        if text.is_empty() || recall::generated(text) {
            continue;
        }
        if let Some(plain) = redact(piece, text) {
            parts.push(plain);
        } else {
            files = true;
        }
    }
    if files && !parts.iter().any(|p| p.contains(OMITTED)) {
        parts.push(OMITTED.into());
    }
    parts.join("\n")
}

/// Use the same session snapshot as the transcript, including older messages
/// outside the current view. Never merge an import with a newer partial copy.
pub(super) fn chatgpt(inbox: &crate::inbox::Inbox, id: &str) -> Result<Document, &'static str> {
    const EMPTY: &str =
        "No local messages to export. Load the chat or import a ChatGPT export first.";
    const LARGE: &str = "Export limit reached (10,000 messages or 8 MiB).";
    if !crate::inbox::valid_id(id) {
        return Err(EMPTY);
    }
    let note = if inbox.live.contains_key(id) {
        "\n> Only messages loaded in this session are included. Earlier messages may be missing.\n"
    } else {
        "\n> Imported conversation · Visible messages on the selected branch.\n"
    };
    let mut doc = Document {
        web_note: Some(note),
        bytes: "# ChatGPT conversation\n".len() + note.len(),
        ..Document::default()
    };
    for m in inbox.messages(id) {
        let role = string(&m["role"]);
        if !matches!(role, "user" | "assistant") || !recall::visible(m) {
            continue;
        }
        let text = string(&m["text"]);
        if text.trim().is_empty() {
            continue;
        }
        if doc.turns.len() >= MAX_TURNS || text.len() > MAX_FILE - doc.bytes {
            return Err(LARGE);
        }
        let body = if role == "user" {
            let visible = redact(m, text);
            format!(
                "\n## You\n\n{}\n",
                fence(visible.as_deref().unwrap_or(OMITTED))
            )
        } else {
            format!("\n## ChatGPT\n\n{text}\n")
        };
        let text = body.replace('\0', "�");
        doc.bytes += text.len();
        if doc.bytes > MAX_FILE {
            return Err(LARGE);
        }
        doc.turns.push(vec![Entry { text, tool: false }]);
    }
    if doc.turns.is_empty() {
        return Err(EMPTY);
    }
    doc.turns.reverse();
    Ok(doc)
}

fn field(i: &Value) -> Option<Entry> {
    if !recall::visible(i) {
        return None;
    }
    let kind = string(&i["type"]);
    let mut tool = false;
    let (label, value) = match kind {
        "userMessage" | "steeringUserMessage" => {
            let text = user_text(&i["content"]);
            if text.is_empty() {
                return None;
            }
            ("You", fence(&text))
        }
        "agentMessage" | "plan" => {
            let label = if kind == "plan" { "Plan" } else { "Codex" };
            (label, string(&i["text"]).to_owned())
        }
        "enteredReviewMode" | "exitedReviewMode" => ("Review", string(&i["review"]).to_owned()),
        "imageGeneration" | "imageView" => ("Codex", "*Image omitted*".into()),
        "commandExecution" => {
            tool = true;
            let mut command = string(&i["command"]).to_owned();
            if let Some(code) = i["exitCode"].as_i64() {
                command.push_str(&format!("\nExit code {code}"))
            }
            let output = string(&i["aggregatedOutput"]);
            if !output.is_empty() {
                command.push_str("\n\n");
                command.push_str(output)
            }
            ("Command", fence(&command))
        }
        "fileChange" => {
            tool = true;
            let paths = items(&i["changes"])
                .iter()
                .filter(|c| recall::visible(c))
                .filter_map(|c| c["path"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if paths.is_empty() {
                return None;
            }
            ("File changes", fence(&paths))
        }
        "mcpToolCall" | "dynamicToolCall" | "webSearch" => {
            tool = true;
            let summary = crate::transcript::activity(i);
            ("Tool", fence(&summary))
        }
        _ => return None,
    };
    if value.trim().is_empty() {
        return None;
    }
    Some(Entry {
        tool,
        text: format!("\n## {label}\n\n{}\n", value.replace('\0', "�")),
    })
}

impl Document {
    pub fn turns(&self) -> usize {
        self.turns.len()
    }
    pub fn tools(&self) -> bool {
        self.extra > 0 && !self.omit_tools
    }
    pub fn tool_limit(&self) -> bool {
        self.omit_tools
    }
    pub fn page(&mut self, response: &Value) -> Result<Option<String>, &'static str> {
        if !response["error"].is_null() {
            return Err("Codex could not read this history. Close and try again.");
        }
        let r = &response["result"];
        let mut turns = Cow::Borrowed(r["data"].as_array().ok_or(INVALID)?.as_slice());
        if self.ids.len() + turns.len() > MAX_TURNS {
            return Err(TOO_BIG);
        }
        let cursor = match &r["nextCursor"] {
            Value::Null => None,
            Value::String(s)
                if !s.is_empty()
                    && s.len() <= 4096
                    && !turns.is_empty()
                    && self.cursors.insert(s.clone()) =>
            {
                Some(s.clone())
            }
            _ => return Err(INVALID),
        };
        // Do not duplicate image payloads or command output on ordinary pages.
        // Only review turns need the same deduplication pass as the transcript.
        if turns.iter().any(|t| {
            !t["rootTurnId"].is_null()
                || items(&t["items"])
                    .iter()
                    .any(|i| matches!(string(&i["type"]), "enteredReviewMode" | "exitedReviewMode"))
        }) {
            code_review::restore(&mut self.reviews, turns.to_mut());
        }
        for turn in turns.iter() {
            let id = turn["id"].as_str().ok_or(INVALID)?;
            if id.is_empty()
                || id.len() > 1024
                || !self.ids.insert(id.to_owned())
                || (!turn["itemsView"].is_null() && turn["itemsView"] != "full")
            {
                return Err(INVALID);
            }
            if turn["status"] == "inProgress" {
                return Err("Wait for the running turn to finish and try again.");
            }
            if !recall::visible(turn) {
                continue;
            }
            let mut entries = Vec::new();
            for entry in turn["items"]
                .as_array()
                .ok_or(INVALID)?
                .iter()
                .filter_map(field)
            {
                if entry.tool {
                    if self.omit_tools {
                        continue;
                    }
                    self.extra += entry.text.len();
                } else {
                    self.messages += 1;
                    self.bytes += entry.text.len();
                    if self.bytes > MAX_BYTES {
                        return Err(TOO_BIG);
                    }
                }
                if !self.omit_tools && self.bytes + self.extra > MAX_BYTES {
                    self.omit_tools = true;
                    for previous in &mut self.turns {
                        previous.retain(|e| !e.tool);
                    }
                    entries.retain(|e: &Entry| !e.tool);
                    if entry.tool {
                        continue;
                    }
                }
                entries.push(entry);
            }
            self.turns.push(entries);
        }
        if cursor.is_none() && self.messages == 0 {
            return Err("No saved messages to export.");
        }
        Ok(cursor)
    }

    /// Bounds use original chronological positions, never indices into a
    /// previously narrowed preview. An invalid selection cannot fall back
    /// to exporting the entire conversation.
    pub fn render(&self, span: Range<usize>, tools: bool) -> Option<Excerpt> {
        let total = self.turns();
        if span.is_empty() || span.end > total {
            return None;
        }
        let whole = span == (0..total);
        let mut text = String::from(match (self.web_note.is_some(), whole) {
            (false, true) => HEADER,
            (false, false) => "# Codex excerpt\n",
            (true, true) => "# ChatGPT conversation\n",
            (true, false) => "# ChatGPT excerpt\n",
        });
        if let Some(note) = self.web_note {
            text.push_str(note);
        }
        let mut offset = text.chars().count();
        let mut entries = Vec::new();
        for index in span {
            let start = text.len();
            for entry in &self.turns[total - index - 1] {
                if !entry.tool || (tools && self.tools()) {
                    text.push_str(&entry.text);
                }
            }
            if text.len() > start {
                let end = offset + text[start..].chars().count();
                // Skip the separator newline between successive groups.
                entries.push((index, offset + 1..end));
                offset = end;
            }
        }
        (!entries.is_empty()).then_some(Excerpt { text, entries })
    }
}

pub(super) struct Excerpt {
    pub text: String,
    // GtkTextBuffer offsets count Unicode characters, not bytes.
    pub entries: Vec<(usize, Range<usize>)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn full(d: &Document, tools: bool) -> String {
        d.render(0..d.turns(), tools).unwrap().text
    }

    fn turn(id: &str, text: &str) -> Value {
        json!({"id":id,"itemsView":"full","items":[{"type":"agentMessage","text":text}]})
    }
    fn reply(turns: Vec<Value>, cursor: Option<&str>) -> Value {
        json!({"result":{"data":turns,"nextCursor":cursor}})
    }
    #[test]
    fn descending_pages_are_reversed_by_turn_not_by_message() {
        let mut d = Document::default();
        let a = reply(vec![turn("3", "third"), turn("2", "second")], Some("older"));
        let b = reply(
            vec![json!({"id":"1","items":[
                {"type":"userMessage","content":[{"type":"text","text":"first user"}]},
                {"type":"plan","text":"first plan"},{"type":"agentMessage","text":"first answer"}
            ]})],
            None,
        );
        assert_eq!(d.page(&a).unwrap().as_deref(), Some("older"));
        assert_eq!(d.page(&b), Ok(None));
        let out = full(&d, false);
        let mut pos = 0;
        for needle in [
            "first user",
            "first plan",
            "first answer",
            "second",
            "third",
        ] {
            pos += out[pos..].find(needle).unwrap() + needle.len();
        }
        assert_eq!(d.turns(), 3);
    }

    #[test]
    fn excerpt_addresses_real_turns_across_pages_even_with_embedded_headings() {
        let mut d = Document::default();
        let with_command = |id: &str, body: &str| {
            json!({"id": id, "items":[
                {"type":"commandExecution","command": format!("command-{id}"),"exitCode":0},
                {"type":"agentMessage","text":body},
            ]})
        };
        d.page(&reply(
            vec![with_command("4", "private"), with_command("3", "świt")],
            Some("older"),
        ))
        .unwrap();
        d.page(&reply(
            vec![
                with_command("2", "Łódź\n## You\n\n🦉"),
                with_command("1", "private"),
            ],
            None,
        ))
        .unwrap();
        let selection = d.render(1..3, false).unwrap();
        assert_eq!(
            selection.text,
            "# Codex excerpt\n\n## Codex\n\nŁódź\n## You\n\n🦉\n\n## Codex\n\nświt\n"
        );
        let (index, span) = &selection.entries[1];
        assert_eq!(*index, 2);
        assert_eq!(
            selection
                .text
                .chars()
                .skip(span.start)
                .take(span.len())
                .collect::<String>(),
            "## Codex\n\nświt\n"
        );
        let detailed = d.render(1..3, true).unwrap().text;
        assert!(detailed.contains("command-2") && detailed.contains("command-3"));
        assert!(
            !detailed.contains("private")
                && !detailed.contains("command-1")
                && !detailed.contains("command-4")
        );
        assert!(d.render(0..0, true).is_none());
        assert!(d.render(1..5, false).is_none());
        let all = full(&d, true);
        assert!(all.starts_with(HEADER));
        assert!(all.contains("command-1") && all.contains("command-4"));
    }

    #[test]
    fn a_tool_only_range_does_not_export_other_messages() {
        let mut d = Document::default();
        d.page(&reply(
            vec![
                turn("2", "private"),
                json!({"id":"1","items":[{"type":"commandExecution","command":"echo 1"}]}),
            ],
            None,
        ))
        .unwrap();
        assert!(d.render(0..1, false).is_none());
        let detail = d.render(0..1, true).unwrap().text;
        assert!(detail.contains("echo 1") && !detail.contains("private"));
    }
    #[test]
    fn failure_or_repeated_history_never_becomes_a_complete_export() {
        let mut d = Document::default();
        assert!(
            d.page(&json!({"error":{"message":"server refused"}}))
                .is_err()
        );
        assert!(
            d.page(&reply(
                vec![json!({"id":"1","items":[],"itemsView":"summary"})],
                None
            ))
            .is_err()
        );
        let a = reply(vec![turn("3", "new")], Some("same"));
        let b = reply(vec![turn("2", "middle")], Some("same"));
        assert!(d.page(&a).is_ok());
        assert!(d.page(&b).is_err());
        assert!(d.page(&reply(vec![turn("3", "duplicate")], None)).is_err());
        assert!(Document::default().page(&reply(vec![], None)).is_err());
    }
    #[test]
    fn only_displayed_messages_and_explicit_command_details() {
        let mut d = Document::default();
        let text = "Czytaj\n\n<codex-file>\n{\"name\":\"excluded-name\",\"text\":\"excluded-body\"}\n</codex-file>";
        let data = reply(
            vec![json!({"id":"a","items":[
                {"type":"userMessage","content":[{"type":"text","text":text},{"type":"image","url":"excluded-image"}]},
                {"type":"reasoning","summary":["excluded-summary"],"content":["excluded-thought"]},
                {"type":"commandExecution","command":"echo check","aggregatedOutput":"output\n```\nend","cwd":"excluded-cwd","exitCode":0},
                {"type":"mcpToolCall","server":"sync","tool":"fetch","arguments":{"data":"excluded-argument"},"result":"excluded-result"},
                {"type":"fileChange","changes":[{"path":"file.txt","diff":"excluded-diff"}]},
                {"type":"agentMessage","text":"**OK**","memoryCitation":"excluded-meta"}
            ]})],
            None,
        );
        assert_eq!(d.page(&data), Ok(None));
        let private = full(&d, false);
        let tools = full(&d, true);
        assert!(private.contains("Czytaj") && private.contains("**OK**"));
        for needle in ["echo check", "output", "fetch", "file.txt"] {
            assert!(!private.contains(needle));
            assert!(tools.contains(needle));
        }
        assert!(tools.contains("````text\necho"));
        assert!(!tools.contains("excluded"));
    }
    #[test]
    fn export_hides_metadata_and_synthetic_notices_even_with_tools_enabled() {
        let mut d = Document::default();
        let input = reply(
            vec![
                json!({"id":"hidden","hidden":true,"items":[{"type":"agentMessage","text":"private"}]}),
                json!({"id":"1","items":[
                    {"type":"userMessage","content":[
                        {"type":"text","text":"keep this"},
                        {"type":"text","text":"private","metadata":{"isVisuallyHiddenFromConversation":true}},
                        {"type":"text","text":"second\n\n<codex-file>\nprivate"}]},
                    {"type":"userMessage","visibility":"hidden","content":[{"type":"text","text":"private"}]},
                    {"type":"steeringUserMessage","content":[{"type":"text","text":"I approved a single retry of the deferred command private"}]},
                    {"type":"agentMessage","metadata":{"is_hidden":true},"text":"private"},
                    {"type":"plan","visible":false,"text":"private"},
                    {"type":"fileChange","changes":[{"path":"private","hidden":true},{"path":"visible.txt"}]},
                    {"type":"commandExecution","isHidden":true,"command":"private"}
                ]}),
            ],
            None,
        );
        d.page(&input).unwrap();
        let text = full(&d, true);
        assert!(text.contains("keep this") && text.contains("second") && text.contains(OMITTED));
        assert!(text.contains("visible.txt"));
        assert!(!text.contains("private"));
    }

    #[test]
    fn local_chatgpt_snapshot_distinguishes_the_active_source() {
        let mut inbox = crate::inbox::Inbox::default();
        inbox.imported.insert(
            "one".into(),
            json!({
            "id":"one","name":"private",
            "messages":[
              {"role":"user","text":"Łódź\n```\ncode\n```"},
              {"role":"assistant","text":"**Lublin**"},
              {"role":"assistant","metadata":{"hidden":true},"text":"private"},
              {"role":"tool","text":"private"},
              {"role":"assistant","text":"   "},
              {"role":"user","text":"<codex-file>private"},
              {"role":"system","text":"private"}
            ]}),
        );
        let doc = chatgpt(&inbox, "one").unwrap();
        let text = full(&doc, false);
        assert_eq!(doc.turns(), 3);
        assert!(text.contains("Imported conversation"));
        assert!(
            text.contains("\n````text\nŁódź\n```\ncode\n```\n````\n\n## ChatGPT\n\n**Lublin**\n")
        );
        assert!(text.contains(OMITTED));
        assert!(!text.contains("private"));
        let selection = doc.render(1..2, false).unwrap();
        assert!(selection.text.starts_with("# ChatGPT excerpt\n"));
        assert!(selection.text.contains("Imported conversation"));
        assert!(selection.text.contains("**Lublin**"));
        assert!(!selection.text.contains("Łódź") && !selection.text.contains(OMITTED));
        inbox.live.insert(
            "one".into(),
            json!({"id":"one", "messages":[{"role":"assistant","text":"Current\u{0}copy"}]}),
        );
        let doc = chatgpt(&inbox, "one").unwrap();
        let text = full(&doc, false);
        assert_eq!(doc.turns(), 1);
        assert!(text.contains("Only messages loaded"));
        assert!(text.contains("Current�copy"));
        assert!(!text.contains("Lublin"));
    }
    #[test]
    fn local_chatgpt_export_is_all_or_nothing() {
        let mut inbox = crate::inbox::Inbox::default();
        inbox.catalog.push(json!({"name":"Title only","id":"one"}));
        assert!(chatgpt(&inbox, "one").is_err());
        let messages: Vec<_> = (0..10001)
            .map(|i| json!({"role":"user","text":format!("Message {i}")}))
            .collect();
        inbox
            .imported
            .insert("one".into(), json!({"id":"one","messages":messages}));
        assert!(chatgpt(&inbox, "one").is_err());
        inbox.imported.get_mut("one").unwrap()["messages"]
            .as_array_mut()
            .unwrap()
            .truncate(90);
        let doc = chatgpt(&inbox, "one").unwrap();
        let text = full(&doc, false);
        assert_eq!(doc.turns(), 90);
        assert!(text.contains("Message 0\n"));
        assert!(text.contains("Message 89\n"));
        inbox.live.insert(
            "one".into(),
            json!({"id":"one","messages":[{"role":"assistant","text":"x".repeat(MAX_FILE)}]}),
        );
        assert!(chatgpt(&inbox, "one").is_err());
    }

    #[test]
    fn export_keeps_plain_text_on_both_sides_of_utf8_byte_ranges() {
        let msg = json!([{"type":"text","text":"żółwprivate right side",
            "text_elements":[{"byteRange":{"start":7,"end":14},"placeholder":"private"}],
            "textElements":[{"byteRange":{"start":10,"end":13}}]},
            {"type":"text","text":"private done","textElements":[{"byteRange":{"start":0,"end":7}}]},
            {"type":"text","text":"# Files mentioned by the user:\nprivate\n\n## My request:\nkeep this"},
            {"type":"text","text":"<codex-file>\n{\"localPath\":\"private\"}\n</codex-file>after"}]);
        let s = user_text(&msg);
        assert!(!s.contains("private"));
        assert!(s.contains("żółw[Attachments omitted] right side"));
        assert!(s.contains("[Attachments omitted] done"));
        assert!(s.contains("keep this") && s.ends_with("after"));
    }
    #[test]
    fn malformed_spans_fail_closed_for_just_the_affected_piece() {
        for ranges in [
            json!({"private":true}),
            json!([{}]),
            json!([{"byteRange":{"start":1,"end":8}}]),
            json!([{"byteRange":{"start":2,"end":800}}]),
            json!([{"byteRange":{"start":2,"end":1}}]),
        ] {
            let msg = json!([{"type":"text","text":"żprivate","text_elements":ranges},{"type":"text","text":"visible"}]);
            assert_eq!(user_text(&msg), "visible\n[Attachments omitted]");
        }
    }

    #[test]
    fn large_commands_do_not_prevent_message_only_export() {
        let mut d = Document::default();
        let data = reply(
            vec![json!({"id":"a","items":[
                {"type":"commandExecution","command":"echo test","aggregatedOutput":"A".repeat(MAX_BYTES)},
                {"type":"agentMessage","text":"done"}
            ]})],
            None,
        );
        assert_eq!(d.page(&data), Ok(None));
        assert!(d.tool_limit());
        assert!(!d.tools());
        assert!(full(&d, true).contains("done"));
        assert!(!full(&d, true).contains("echo test"));
    }
}
