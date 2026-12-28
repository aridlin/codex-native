use super::{Error, id};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub rows: Vec<Row>,
    pub next: Option<u32>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub current: String,
    pub messages: Vec<Message>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
}

fn identifier(value: &Value) -> Result<&str, Error> {
    value.as_str().filter(|s| id(s)).ok_or(Error::InvalidData)
}
impl Page {
    pub(super) fn parse(data: &Value, offset: u32, limit: u32) -> Result<Self, Error> {
        let items = data["items"].as_array().ok_or(Error::InvalidData)?;
        if items.len() > limit as usize {
            return Err(Error::InvalidData);
        }
        let end = offset
            .checked_add(items.len() as u32)
            .ok_or(Error::InvalidData)?;
        let more = data["total"]
            .as_u64()
            .map_or(items.len() == limit as usize, |n| u64::from(end) < n);
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for row in items {
            let key = identifier(&row["id"])?;
            if row["is_archived"] == true || !seen.insert(key) {
                continue;
            }
            rows.push(Row {
                id: key.into(),
                title: row["title"].as_str().unwrap_or("").into(),
                updated_at: row["update_time"]
                    .as_f64()
                    .filter(|t| *t > 0.0 && *t <= 253402300799.0)
                    .unwrap_or_default() as i64,
            });
        }
        Ok(Self {
            rows,
            next: (more && end > offset).then_some(end),
        })
    }
}
pub(super) fn visible(v: &Value) -> bool {
    ![
        "is_visually_hidden_from_conversation",
        "is_user_system_message",
        "is_system_message",
        "is_hidden",
    ]
    .iter()
    .any(|key| v[*key] == true || v["metadata"][*key] == true)
}
impl Message {
    pub(super) fn parse(v: &Value) -> Result<Option<Self>, Error> {
        if !visible(v) {
            return Ok(None);
        }
        let Some(role @ ("assistant" | "user")) = v["author"]["role"].as_str() else {
            return Ok(None);
        };
        if v["recipient"].as_str().is_some_and(|s| s != "all")
            || v["channel"]
                .as_str()
                .is_some_and(|s| !matches!(s, "final" | "commentary"))
        {
            return Ok(None);
        }
        let content = &v["content"];
        if !matches!(
            content["content_type"].as_str(),
            Some("text" | "multimodal_text")
        ) {
            return Ok(None);
        }
        let Some(parts) = content["parts"].as_array() else {
            return Ok(None);
        };
        let mut text = String::new();
        for piece in parts {
            if let Some(part) = piece.as_str() {
                text.push_str(part)
            } else if piece["content_type"] == "text"
                && visible(piece)
                && let Some(part) = piece["text"].as_str()
            {
                text.push_str(part)
            }
        }
        Ok(Some(Self {
            id: identifier(&v["id"])?.into(),
            role: role.into(),
            text,
        }))
    }
}

impl Thread {
    pub(super) fn parse(v: &Value, requested: &str) -> Result<Self, Error> {
        for key in ["id", "conversation_id"] {
            if let Some(value) = v.get(key)
                && value.as_str() != Some(requested)
            {
                return Err(Error::WrongConversation);
            }
        }
        let nodes = v["mapping"].as_object().ok_or(Error::InvalidData)?;
        let current = identifier(&v["current_node"])?;
        let mut cursor = Some(current);
        let mut messages = Vec::new();
        let mut seen = HashSet::new();
        while let Some(key) = cursor {
            if !seen.insert(key) {
                return Err(Error::InvalidData);
            }
            let node = nodes
                .get(key)
                .filter(|v| v.is_object())
                .ok_or(Error::InvalidData)?;
            if visible(node)
                && let Some(msg) = Message::parse(&node["message"])?
                && !msg.text.is_empty()
            {
                messages.push(msg)
            }
            cursor = match node.get("parent") {
                Some(Value::Null) | None => None,
                Some(value) => Some(identifier(value)?),
            }
        }
        messages.reverse();
        Ok(Self {
            id: requested.into(),
            current: current.into(),
            messages,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn no_cross_thread_reads_or_broken_parent_chains() {
        let mut value = json!({"id":"first","current_node":"a","mapping":{"a":{"parent":"b"},"b":{"parent":"a"}}});
        assert_eq!(
            Thread::parse(&value, "second"),
            Err(Error::WrongConversation)
        );
        assert_eq!(Thread::parse(&value, "first"), Err(Error::InvalidData));
        value["mapping"]["a"]["parent"] = json!("missing");
        assert_eq!(Thread::parse(&value, "first"), Err(Error::InvalidData));
    }
    #[test]
    fn offset_counts_raw_rows_and_stops_on_empty_response() {
        let data =
            json!({"items":[{"id":"demo"},{"id":"demo"},{"id":"x","is_archived":true}],"total":50});
        let page = Page::parse(&data, 7, 3).unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.next, Some(10));
        assert_eq!(
            Page::parse(&json!({"items":[],"total":50}), 10, 3)
                .unwrap()
                .next,
            None
        );
    }
    #[test]
    fn transcript_filters_tools_private_fields_and_unsupported_media() {
        let mut v = json!({"author":{"role":"assistant"},"id":"m","content":{"content_type":"multimodal_text","parts":["hello",{"content_type":"image_asset_pointer","text":"private"}]}});
        assert_eq!(Message::parse(&v).unwrap().unwrap().text, "hello");
        for (k, t) in [
            ("channel", json!("analysis")),
            ("recipient", json!("tool")),
            ("author", json!({"role":"developer"})),
            (
                "metadata",
                json!({"is_visually_hidden_from_conversation":true}),
            ),
        ] {
            let mut item = v.clone();
            item[k] = t;
            assert_eq!(Message::parse(&item).unwrap(), None);
        }
        v["content"]["content_type"] = json!("reasoning_recap");
        assert_eq!(Message::parse(&v).unwrap(), None);
    }
}
