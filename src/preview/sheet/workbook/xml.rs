//! Streaming reader for the UTF-8 office XML subset. Only XML literals and
//! numeric character references are decoded. Reject all other declarations.
use super::{Result, entities};

pub enum Event<'a> {
    Start(&'a str, Attributes<'a>),
    Text(&'a str),
    End(&'a str),
}

pub struct Attributes<'a>(Vec<(&'a str, &'a str)>);

impl Attributes<'_> {
    pub fn get(&self, key: &str) -> Option<String> {
        let (_, value) = self.0.iter().find(|(k, _)| local(k) == key)?;
        let mut out = String::new();
        entities(value, &mut out);
        Some(out)
    }
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

const INVALID: &str = "Invalid worksheet XML.";

pub fn read(xml: &[u8], mut visit: impl FnMut(Event<'_>) -> Result<()>) -> Result<()> {
    let mut tail = std::str::from_utf8(xml).map_err(|_| INVALID)?;
    tail = tail.trim_start_matches('\u{feff}');
    if tail.contains('\0') {
        return Err(INVALID);
    }
    let mut stack = Vec::new();
    let mut root = false;
    while !tail.is_empty() {
        let (body, after) = match tail.split_once('<') {
            Some((_, "")) => return Err(INVALID),
            Some(parts) => parts,
            None => (tail, ""),
        };
        if !body.is_empty() {
            if stack.is_empty() && !body.trim().is_empty() {
                return Err(INVALID);
            }
            visit(Event::Text(body))?;
        }
        tail = after;
        if let Some(comment) = tail.strip_prefix("!--") {
            tail = comment.split_once("-->").ok_or(INVALID)?.1;
        } else if let Some(pi) = tail.strip_prefix('?') {
            tail = pi.split_once("?>").ok_or(INVALID)?.1;
        } else if tail.starts_with('!') {
            return Err("Unsupported spreadsheet XML declaration.");
        } else if let Some(end) = tail.strip_prefix('/') {
            let (name, rest) = end.split_once('>').ok_or(INVALID)?;
            let name = name.trim_end();
            if stack.pop() != Some(name) {
                return Err(INVALID);
            }
            visit(Event::End(local(name)))?;
            tail = rest;
        } else if !tail.is_empty() {
            let n = tail
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .ok_or(INVALID)?;
            let name = &tail[..n];
            if n == 0 || n > 256 || stack.len() >= 96 || (stack.is_empty() && root) {
                return Err(INVALID);
            }
            root = true;
            tail = tail[n..].trim_start();
            let mut attrs = Vec::new();
            while !tail.starts_with(['/', '>']) {
                let (key, rest) = tail.split_once('=').ok_or(INVALID)?;
                let rest = rest.trim_start();
                let quote = rest
                    .chars()
                    .next()
                    .filter(|c| matches!(c, '\'' | '"'))
                    .ok_or(INVALID)?;
                let (value, rest) = rest[1..].split_once(quote).ok_or(INVALID)?;
                if key.len() > 256
                    || key.contains(['<', '>'])
                    || key.trim_end().is_empty()
                    || value.contains('<')
                    || attrs.len() >= 256
                {
                    return Err(INVALID);
                }
                attrs.push((key.trim_end(), value));
                tail = rest.trim_start();
            }
            visit(Event::Start(local(name), Attributes(attrs)))?;
            if let Some(rest) = tail.strip_prefix("/>") {
                visit(Event::End(local(name)))?;
                tail = rest;
            } else {
                stack.push(name);
                tail = tail.strip_prefix('>').ok_or(INVALID)?;
            }
        }
    }
    (root && stack.is_empty()).then_some(()).ok_or(INVALID)
}
