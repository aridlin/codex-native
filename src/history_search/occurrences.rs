//! An occurrence can live far outside the loaded transcript. The server
//! supplies an inclusive turn cursor, so preview one turn without replaying
//! the intervening history or marking the conversation as read.
use super::{Destination, string};
use crate::transcript::{items, message_key};
use serde_json::{Value, json};
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct Hit {
    pub destination: Destination,
    cursor: String,
    pub snippet: String,
    pub span: Range<usize>,
}
impl Hit {
    pub fn request(&self, thread: &str) -> Value {
        json!({"threadId":thread,"cursor":self.cursor,"sortDirection":"desc",
            "limit":1,"itemsView":"full","deferImages":true})
    }

    pub fn parse(row: &Value, previous: Option<&Destination>) -> Option<Self> {
        let key = message_key(string(&row["turnId"]), string(&row["itemId"]))?;
        let cursor = row["turnCursor"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 65536)?;
        let text = row["snippet"]
            .as_str()
            .filter(|s| s.len() <= 8192 && !s.contains('\0'))?;
        let start = usize::try_from(row["snippetMatchRange"]["start"].as_u64()?).ok()?;
        let end = usize::try_from(row["snippetMatchRange"]["end"].as_u64()?).ok()?;
        let span = utf16_span(text, start, end)?;
        let index = previous.filter(|d| d.key == key).map_or(0, |d| d.index + 1);
        // Keep byte offsets intact for Pango. Newlines in snippets can
        // otherwise force the actual match below the two visible lines.
        let snippet = text.replace(['\n', '\r', '\t'], " ");
        Some(Self {
            destination: Destination { key, index },
            cursor: cursor.to_owned(),
            snippet,
            span,
        })
    }

    pub fn message(&self, result: &Value, term: &str) -> Option<Preview> {
        let [turn] = items(&result["data"]) else {
            return None;
        };
        let item = items(&turn["items"]).iter().find(|i| {
            message_key(string(&turn["id"]), string(&i["id"])).as_ref()
                == Some(&self.destination.key)
        })?;
        let (role, body) = match string(&item["type"]) {
            "agentMessage" => ("CODEX", string(&item["text"]).to_owned()),
            "userMessage" | "steeringUserMessage" => {
                ("YOU", crate::attachments::history(&item["content"]).0)
            }
            _ => return None,
        };
        let body = body.replace('\0', "�");
        let text = gtk::glib::GString::from(body);
        let pattern = crate::find::literal(term)?;
        let found = pattern
            .match_(text.as_gstr(), gtk::glib::RegexMatchFlags::empty())
            .ok()?;
        for _ in 0..self.destination.index {
            if !found.next().ok()? {
                return None;
            }
        }
        let (a, b) = found.fetch_pos(0)?;
        let a = usize::try_from(a).ok()?;
        let b = usize::try_from(b).ok()?;
        Some(excerpt(role, &text, a, b))
    }
}
pub(super) fn excerpt(role: &'static str, text: &str, a: usize, b: usize) -> Preview {
    // Keep the selected text near the top even in a tall code block.
    let context = text[..a]
        .char_indices()
        .rev()
        .nth(320)
        .map_or(0, |(i, _)| i);
    let start = text[context..a]
        .rmatch_indices('\n')
        .nth(3)
        .map_or(context, |(i, _)| context + i + 1);
    let end = text[b..]
        .char_indices()
        .nth(1400)
        .map_or(text.len(), |(i, _)| b + i);
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < text.len() { "…" } else { "" };
    let span = (prefix.len() + a - start)..(prefix.len() + b - start);
    let text = format!("{prefix}{}{suffix}", &text[start..end]);
    Preview { role, text, span }
}
#[derive(Clone)]
pub(super) struct Preview {
    pub role: &'static str,
    pub text: String,
    pub span: Range<usize>,
}

fn utf16_span(s: &str, start: usize, end: usize) -> Option<Range<usize>> {
    if end <= start {
        return None;
    }
    let mut units = 0;
    let mut from = None;
    for (i, c) in s.char_indices() {
        if units == start {
            from = Some(i);
        }
        units += c.len_utf16();
        if units == end {
            return Some(from?..i + c.len_utf8());
        }
        if units > end {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snippet_range_uses_utf16_and_rejects_split_surrogates() {
        let text = "🦉 Łódź! Łódź";
        let span = utf16_span(text, 9, 13).unwrap();
        assert_eq!(&text[span.clone()], "Łódź");
        assert_eq!(span.start, text.rfind("Łódź").unwrap());
        for (start, end) in [(1, 3), (0, 1), (3, 3), (3, 100)] {
            assert_eq!(utf16_span(text, start, end), None);
        }
    }
    #[test]
    fn exact_turn_and_item_ordinal_across_pages() {
        let mut row = json!({"turnId":"t","itemId":"i","turnCursor":"?old","snippet":"Blue blue","snippetMatchRange":{"start":0,"end":4}});
        let first = Hit::parse(&row, None).unwrap();
        row["snippetMatchRange"] = json!({"start":5,"end":9});
        let second = Hit::parse(&row, Some(&first.destination)).unwrap();
        let data = json!({"data":[{"id":"t","items":[{"id":"i","type":"agentMessage","text":"Blue and blue"}]}]});
        let msg = second.message(&data, "blue").unwrap();
        assert_eq!(&msg.text[msg.span], "blue");
        assert!(second.message(&data, "and").is_none());
        assert_eq!(second.request("A")["cursor"], "?old");
        row["turnId"] = json!("t2");
        let next = Hit::parse(&row, Some(&second.destination)).unwrap();
        assert_eq!(next.destination.index, 0);
        assert!(next.message(&data, "blue").is_none());
    }
}
