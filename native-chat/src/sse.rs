//! Streaming decoder for UTF-8 server-sent events.
use std::io::{self, BufRead};

const MAX_EVENT: usize = 4 * 1024 * 1024;

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "SSE event exceeds 4 MiB")
}

/// Dispatch complete events up to the first callback returning false.
/// The byte limit includes fields, comments and their line endings, excluding
/// the blank separator. EOF discards a partial event, including its last line.
pub fn read<R: BufRead>(
    mut reader: R,
    mut handle: impl FnMut(&str, &str) -> io::Result<bool>,
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut name = String::new();
    let mut data = String::new();
    let mut remaining = MAX_EVENT;
    let mut first = true;
    let mut after_cr = false;

    loop {
        let chunk = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if chunk.is_empty() {
            return Ok(());
        }
        // A CR completes its line immediately. Never wait for another packet
        // to decide whether to dispatch an event ending in a bare CR.
        if after_cr {
            after_cr = false;
            if chunk[0] == b'\n' {
                if remaining != MAX_EVENT {
                    remaining = remaining.checked_sub(1).ok_or_else(too_large)?;
                }
                reader.consume(1);
                continue;
            }
        }
        let end = chunk.iter().position(|&b| b == b'\r' || b == b'\n');
        let n = end.unwrap_or(chunk.len());
        remaining = remaining.checked_sub(n).ok_or_else(too_large)?;
        line.extend_from_slice(&chunk[..n]);
        let Some(end) = end else {
            reader.consume(n);
            continue;
        };
        after_cr = chunk[end] == b'\r';
        reader.consume(end + 1);

        let mut text = std::str::from_utf8(&line)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if first {
            text = text.strip_prefix('\u{feff}').unwrap_or(text);
            first = false;
        }
        if text.is_empty() {
            if let Some(payload) = data.strip_suffix('\n') {
                let event = if name.is_empty() { "message" } else { &name };
                if !handle(event, payload)? {
                    return Ok(());
                }
            }
            name.clear();
            data.clear();
            remaining = MAX_EVENT;
        } else {
            remaining = remaining.checked_sub(1).ok_or_else(too_large)?;
            let (field, value) = text.split_once(':').unwrap_or((text, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => {
                    name.clear();
                    name.push_str(value);
                }
                "data" => {
                    data.push_str(value);
                    data.push('\n');
                }
                _ => {} // Comments, id, retry, and unknown fields.
            }
        }
        line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, ErrorKind};

    fn decode(bytes: &[u8], packet: usize) -> io::Result<Vec<(String, String)>> {
        let mut events = Vec::new();
        read(BufReader::with_capacity(packet, bytes), |event, data| {
            events.push((event.to_owned(), data.to_owned()));
            Ok(true)
        })?;
        Ok(events)
    }

    #[test]
    fn fragmented_bom_utf8_and_mixed_line_endings() {
        let stream = "\u{feff}event: delta\r\n: ping\rdata: żółw 🦀\ndata:  a:b \r\n\r\n\
                      data: \u{feff}keep\r\rdata\n\n";
        for packet in 1..=stream.len() {
            assert_eq!(
                decode(stream.as_bytes(), packet).unwrap(),
                [
                    ("delta".into(), "żółw 🦀\n a:b ".into()),
                    ("message".into(), "\u{feff}keep".into()),
                    ("message".into(), String::new()),
                ]
            );
        }
    }

    #[test]
    fn field_rules_and_incomplete_eof() {
        let stream = b"event: unused\n\n: keepalive\nid: 42\nretry: 1\n\n\
                       event: first\nevent: second\ndata:\ndata: x\ndata\n\n\
                       event:\ndata:y\n\ndata: unfinished\n";
        assert_eq!(
            decode(stream, 3).unwrap(),
            [
                ("second".into(), "\nx\n".into()),
                ("message".into(), "y".into()),
            ]
        );
        assert!(decode(b"data: partial\xf0", 1).unwrap().is_empty());
        assert_eq!(
            decode(b"data:\xff\n\n", 1).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn stop_and_callback_errors_are_final() {
        let mut bytes = &b"data: done\r\rdata:\xff\n\n"[..];
        read(&mut bytes, |event, payload| {
            assert_eq!((event, payload), ("message", "done"));
            Ok(false)
        })
        .unwrap();
        assert_eq!(bytes, b"data:\xff\n\n");
        let err = read(&b"data:x\n\n"[..], |_, _| Err(ErrorKind::BrokenPipe.into())).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn bounded_before_line_growth_and_across_fields() {
        let mut block = b"data:".to_vec();
        block.resize(MAX_EVENT - 2, b'x');
        block.extend_from_slice(b"\r\n\r\ndata: next\n\n");
        let events = decode(&block, 8191).unwrap();
        assert_eq!(events[0].1.len(), MAX_EVENT - 7);
        assert_eq!(events[1].1, "next");
        block.insert(5, b'x');
        assert_eq!(
            decode(&block, 4096).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        let mut large = b":ignored\ndata:".to_vec();
        large.resize(MAX_EVENT + 1, b'x');
        assert_eq!(
            decode(&large, 8192).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
}
