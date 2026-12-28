//! Offline ChatGPT export reader. Only visible text on the selected branch
//! leaves this module. ZIP entries are streamed to stdout, never extracted.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

const MIB: usize = 1024 * 1024;
const PART_LIMIT: usize = 128 * MIB;
const TOTAL_LIMIT: usize = 512 * MIB;
const SIZE_ERROR: &str = "Export is too large. Choose a smaller conversations JSON file.";
const JSON_ERROR: &str = "Cannot read this conversations JSON. Choose an original ChatGPT export.";

fn bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > limit {
        return Err(SIZE_ERROR.into());
    }
    Ok(data)
}

fn unzip(path: &Path, entry: Option<&str>, limit: usize) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("/usr/bin/unzip");
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(name) = entry {
        cmd.args(["-p", "-P", ""]).arg(path).arg(name);
    } else {
        cmd.arg("-Z1").arg(path);
    }
    let mut child = cmd.spawn().map_err(
        |_| "ZIP import needs /usr/bin/unzip. You can also choose a conversations JSON file.",
    )?;
    let data = bounded(child.stdout.take().unwrap(), limit);
    if data.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let data = data?;
    if !status.success() {
        return Err("Cannot read this ZIP. Choose an unencrypted ChatGPT export.".into());
    }
    Ok(data)
}

fn is_part(path: &str) -> bool {
    // Info-ZIP interprets patterns even without a shell. Only pass literal,
    // relative names with no option prefix or wildcard characters.
    if path.len() > 1024
        || path.contains(['*', '?', '[', ']', '\\', ':'])
        || path.chars().any(char::is_control)
        || path
            .split('/')
            .any(|p| matches!(p, "" | "." | "..") || p.starts_with('-'))
    {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    let mut components = lower.rsplit('/');
    let Some(stem) = components.next().and_then(|n| n.strip_suffix(".json")) else {
        return false;
    };
    if stem == "conversations" {
        return true;
    }
    let number = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if components.next() == Some("conversations") && number(stem) {
        return true;
    }
    let Some(suffix) = stem.strip_prefix("conversations") else {
        return false;
    };
    let suffix = suffix.trim_start_matches(['-', '_', '.', ' ']);
    let suffix = suffix
        .strip_prefix("part")
        .unwrap_or(suffix)
        .trim_start_matches(['-', '_', '.', ' ']);
    number(suffix)
        || suffix
            .split_once("-of-")
            .is_some_and(|(a, b)| number(a) && number(b))
}

fn timestamp(v: &Value) -> i64 {
    let raw = v.as_str().unwrap_or("").trim();
    if let Some(n) = v.as_f64().or_else(|| raw.parse::<f64>().ok()) {
        if !n.is_finite() || n < 0. {
            return 0;
        }
        let seconds = if n >= 1e17 {
            n / 1e9
        } else if n >= 1e14 {
            n / 1e6
        } else if n >= 1e11 {
            n / 1e3
        } else {
            n
        };
        return seconds as i64;
    }
    if !raw.contains('T') || raw.contains('\0') {
        return 0;
    }
    gtk::glib::DateTime::from_iso8601(raw, None).map_or(0, |dt| dt.to_unix().max(0))
}

fn visible(record: &Value) -> bool {
    crate::recall::visible(record)
        && ["is_user_system_message", "is_system_message"]
            .iter()
            .all(|key| record[*key] != true && record["metadata"][*key] != true)
}

fn text_content(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(text_content)
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(obj) => {
            let kind = obj
                .get("content_type")
                .or_else(|| obj.get("type"))
                .and_then(Value::as_str);
            if !matches!(
                kind,
                None | Some("text" | "multimodal_text" | "input_text" | "output_text")
            ) || !visible(value)
            {
                return String::new();
            }
            if let Some(parts) = obj.get("parts") {
                text_content(parts)
            } else {
                value["text"].as_str().unwrap_or("").to_owned()
            }
        }
        _ => String::new(),
    }
}

fn message_time(m: &Value) -> i64 {
    ["update_time", "create_time", "createdAt", "timestamp"]
        .iter()
        .map(|k| timestamp(&m[*k]))
        .max()
        .unwrap_or(0)
}

fn branch(chat: &Value) -> Vec<&Value> {
    let Some(nodes) = chat["mapping"].as_object() else {
        return chat["messages"].as_array().into_iter().flatten().collect();
    };
    let current = chat["current_node"]
        .as_str()
        .or_else(|| chat["currentNode"].as_str());
    // Older exports may omit current_node. Use a single latest leaf rather
    // than concatenating abandoned edits and regenerated responses.
    let mut cursor = current.or_else(|| {
        nodes
            .iter()
            .filter(|(_, n)| n["children"].as_array().is_none_or(Vec::is_empty))
            .max_by_key(|(_, n)| message_time(&n["message"]))
            .map(|(id, _)| id.as_str())
    });
    let mut seen = HashSet::new();
    let mut messages = Vec::new();
    while let Some(id) = cursor {
        if !seen.insert(id) {
            break;
        }
        let Some(node) = nodes.get(id) else {
            break;
        };
        if visible(node) {
            messages.push(&node["message"]);
        }
        cursor = node["parent"].as_str();
    }
    messages.reverse();
    messages
}

#[derive(Default)]
struct History {
    rows: HashMap<String, Value>,
    text_size: usize,
    messages: usize,
}

impl History {
    fn add(&mut self, chat: &Value) -> Result<(), String> {
        if !chat["mapping"].is_object() && !chat["messages"].is_array() {
            if let Some(items) = chat.as_array() {
                for item in items {
                    self.add(item)?;
                }
            } else if let Some(child) = ["conversations", "items", "data", "conversation"]
                .iter()
                .find_map(|k| chat.get(*k))
            {
                self.add(child)?;
            }
            return Ok(());
        }
        let Some(id) = ["conversation_id", "id", "conversationId"]
            .iter()
            .filter_map(|k| chat[*k].as_str())
            .find(|s| {
                !s.is_empty()
                    && s.len() <= 160
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
        else {
            return Ok(());
        };
        let mut updated = message_time(chat).max(timestamp(&chat["updatedAt"]));
        let mut messages = Vec::new();
        let mut first_line = None;
        for m in branch(chat) {
            let Some(role @ ("user" | "assistant")) =
                m["author"]["role"].as_str().or_else(|| m["role"].as_str())
            else {
                continue;
            };
            if !visible(m)
                || !matches!(m["recipient"].as_str(), None | Some("all" | "user"))
                || !matches!(m["channel"].as_str(), None | Some("final"))
            {
                continue;
            }
            let mut text = text_content(m.get("content").unwrap_or(&m["text"]));
            text.retain(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
            if text.trim().is_empty() {
                continue;
            }
            self.text_size += text.len();
            self.messages += 1;
            if self.text_size > 96 * MIB || self.messages > 300_000 {
                return Err(SIZE_ERROR.into());
            }
            updated = updated.max(message_time(m));
            if role == "user" && first_line.is_none() {
                first_line = text
                    .trim()
                    .lines()
                    .next()
                    .map(|s| s.chars().take(100).collect::<String>());
            }
            messages.push(json!({"role":role,"text":text}));
        }
        if messages.is_empty()
            || self
                .rows
                .get(id)
                .is_some_and(|r| r["updatedAt"].as_i64().unwrap_or_default() >= updated)
        {
            return Ok(());
        }
        let mut name = chat["title"]
            .as_str()
            .or_else(|| chat["name"].as_str())
            .unwrap_or("")
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect::<String>();
        if name.is_empty() {
            name = first_line.unwrap_or_else(|| "ChatGPT conversation".to_owned());
        }
        self.rows.insert(
            id.to_owned(),
            json!({"id":id,"name":name,"updatedAt":updated,"messages":messages}),
        );
        Ok(())
    }

    fn parse(&mut self, data: &[u8]) -> Result<(), String> {
        let data = data
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(data)
            .trim_ascii();
        if !data.starts_with(b"[") {
            let doc: Value = serde_json::from_slice(data).map_err(|_| JSON_ERROR)?;
            return self.add(&doc);
        }
        // Decode one conversation at a time in the usual array format.
        // This releases the much larger mapping and metadata as we go.
        let mut remaining = data[1..].strip_suffix(b"]").ok_or(JSON_ERROR)?.trim_ascii();
        while !remaining.is_empty() {
            let mut stream = serde_json::Deserializer::from_slice(remaining).into_iter::<Value>();
            let item = stream.next().ok_or(JSON_ERROR)?.map_err(|_| JSON_ERROR)?;
            self.add(&item)?;
            remaining = remaining[stream.byte_offset()..].trim_ascii_start();
            if !remaining.is_empty() {
                remaining = remaining
                    .strip_prefix(b",")
                    .ok_or(JSON_ERROR)?
                    .trim_ascii_start();
                if remaining.is_empty() {
                    return Err(JSON_ERROR.into());
                }
            }
        }
        Ok(())
    }
}

pub fn read(path: &Path) -> Result<Vec<Value>, String> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err("Choose a local JSON file or ZIP archive.".into());
    }
    let mut history = History::default();
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let names = unzip(&path, None, 8 * MIB)?;
        let mut parts = names
            .split(|b| *b == b'\n')
            .filter_map(|s| std::str::from_utf8(s).ok())
            .filter(|name| is_part(name))
            .collect::<Vec<_>>();
        if parts.is_empty() {
            return Err("No conversations JSON found in this ZIP.".into());
        }
        if parts.len() > 256 {
            return Err(SIZE_ERROR.into());
        }
        parts.sort_unstable();
        parts.dedup();
        let mut remaining = TOTAL_LIMIT;
        for part in parts {
            let data = unzip(&path, Some(part), remaining.min(PART_LIMIT))?;
            remaining -= data.len();
            history.parse(&data)?;
        }
    } else {
        let file = fs::File::open(&path).map_err(|e| e.to_string())?;
        history.parse(&bounded(file, PART_LIMIT)?)?;
    }
    if history.rows.is_empty() {
        return Err("No readable ChatGPT conversations found in this export.".into());
    }
    let mut rows: Vec<_> = history.rows.into_values().collect();
    rows.sort_unstable_by(|a, b| {
        b["updatedAt"]
            .as_i64()
            .cmp(&a["updatedAt"].as_i64())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_branch_excludes_hidden_and_regenerated_text() {
        let chat = json!({
            "conversation_id":"active-01","title":"A chat","current_node":"active",
            "mapping":{
                "root":{"message":{"author":{"role":"system"},"content":{"parts":["internal"]}}},
                "ask":{"parent":"root","message":{"author":{"role":"user"},"create_time":100,
                    "content":{"content_type":"multimodal_text","parts":["question",{"content_type":"image_asset_pointer","asset_pointer":"hidden"}]}}},
                "old":{"parent":"ask","message":{"author":{"role":"assistant"},"content":{"parts":["discarded"]}}},
                "hidden":{"parent":"ask","message":{"author":{"role":"user"},"metadata":{"is_visually_hidden_from_conversation":true},"content":{"parts":["hidden"]}}},
                "thought":{"parent":"hidden","message":{"author":{"role":"assistant"},"content":{"content_type":"thoughts","text":"hidden"}}},
                "active":{"parent":"thought","message":{"author":{"role":"assistant"},"create_time":102.5,"content":{"parts":["visible"]}}}
            }
        });
        let mut h = History::default();
        h.parse(&serde_json::to_vec(&json!({"data":{"conversations":[chat]}})).unwrap())
            .unwrap();
        assert_eq!(
            h.rows["active-01"],
            json!({"id":"active-01","name":"A chat","updatedAt":102,
            "messages":[{"role":"user","text":"question"},{"role":"assistant","text":"visible"}]})
        );
    }
    #[test]
    fn flat_export_honors_hidden_records_and_parts() {
        let mut h = History::default();
        h.add(&json!({"id":"example","messages":[
            {"role":"user","visible":false,"text":"hidden"},
            {"role":"assistant","metadata":{"visibility":"hidden"},"text":"hidden"},
            {"role":"assistant","isVisuallyHiddenFromConversation":true,"text":"hidden"},
            {"role":"user","content":{"parts":["visible",{"isHidden":true,"text":"hidden"}]}},
            {"role":"assistant","recipient":"tools","text":"hidden"}
        ]}))
        .unwrap();
        assert_eq!(
            h.rows["example"]["messages"],
            json!([{"role":"user","text":"visible"}])
        );
    }

    #[test]
    fn cycles_invalid_ids_and_bad_arrays() {
        let mut h = History::default();
        h.add(&json!({"id":"cycle","mapping":{"a":{"parent":"a","message":{"role":"user","content":"first line\nmore"}}},"current_node":"a"})).unwrap();
        assert_eq!(h.rows["cycle"]["name"], "first line");
        assert_eq!(h.rows["cycle"]["messages"].as_array().unwrap().len(), 1);
        h.add(&json!({"id":"../../bad","messages":[{"role":"assistant","text":"bad"}]}))
            .unwrap();
        assert_eq!(h.rows.len(), 1);
        assert!(h.parse(b"[{},]").is_err());
        assert!(h.parse(b"[{}{}]").is_err());
        assert!(h.parse(b"[").is_err());
        assert!(bounded(&b"data"[..], 3).is_err());
    }
    #[test]
    fn export_times_and_numbered_parts() {
        for t in [
            json!(1704067200.25),
            json!("1704067200000"),
            json!("2024-01-01T00:00:00Z"),
        ] {
            assert_eq!(timestamp(&t), 1704067200);
        }
        for file in [
            "conversations.json",
            "a/conversations-001.json",
            "conversations/12.json",
            "conversations.part-2-of-3.json",
        ] {
            assert!(is_part(file));
        }
        for file in [
            "../conversations.json",
            "C:/conversations.json",
            "*/conversations.json",
            "/conversations.json",
            "-x/conversations.json",
            "other.json",
        ] {
            assert!(!is_part(file));
        }
    }

    #[test]
    fn split_zip_only_imports_conversations_and_prefers_latest() {
        if !Path::new("/usr/bin/zip").is_file() || !Path::new("/usr/bin/unzip").is_file() {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "chat-export-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let row = |id: &str, time: i64| json!({"id":id,"update_time":time,"messages":[{"role":"user","text":"example"}]});
        fs::write(
            dir.join("conversations-000.json"),
            json!([row("first", 1), row("second", 2)]).to_string(),
        )
        .unwrap();
        fs::write(
            dir.join("conversations-001.json"),
            json!([row("first", 3)]).to_string(),
        )
        .unwrap();
        fs::write(dir.join("other.json"), "invalid unrelated content").unwrap();
        let status = Command::new("/usr/bin/zip")
            .current_dir(&dir)
            .args([
                "-q",
                "data.zip",
                "conversations-000.json",
                "conversations-001.json",
                "other.json",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let result = read(&dir.join("data.zip"));
        fs::remove_dir_all(&dir).unwrap();
        let rows = result.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "first");
        assert_eq!(rows[0]["updatedAt"], 3);
        assert_eq!(rows[1]["id"], "second");
    }
}
