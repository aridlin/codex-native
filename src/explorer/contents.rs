//! Explicit literal search. A worker retains only matching snippets and file
//! identities. The original, scoped selection is revalidated on user actions.
use super::{Entry, Patterns, Root, fd, tree, ui, unsafe_char, walk};
use gtk::{glib, prelude::*};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::Weak,
    time::{Duration, Instant},
};

const MAX_FILES: usize = 10_000;
const MAX_FILE: u64 = 512 * 1024; // Same limit as the read-only text preview.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINES: usize = 1_000;
const MAX_TIME: Duration = Duration::from_secs(10);
const CANCELLED: &str = "File search closed.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Version {
    dev: u64,
    ino: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl From<&Metadata> for Version {
    fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Hit {
    pub line: usize,
    pub version: Version,
    snippet: String,
}

impl Hit {
    pub fn widget(&self, path: &str) -> gtk::Box {
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
        lines.set_margin_top(4);
        lines.set_margin_bottom(4);
        let name = ui::short(&format!("{path}  ·  L{}", self.line));
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.add_css_class("minor");
        lines.append(&name);
        let detail = ui::short("");
        detail.set_markup(&self.snippet);
        lines.append(&detail);
        lines
    }
}

pub(super) fn validate(query: &str) -> Result<(), &'static str> {
    if query.trim().is_empty() {
        return Err("Type to search text in this folder and below");
    }
    if query.chars().count() > 256 || query.contains(['\n', '\r', '\u{2029}']) {
        return Err("Use a single line of up to 256 characters");
    }
    Ok(())
}

pub(super) fn tooltip(status: &str) -> String {
    tree::tooltip(&format!(
        "{status}\nCase-insensitive literal text · one result per matching line\nUp to {MAX_LINES} lines, {MAX_FILES} files, {} MiB and {} seconds.\nSkips binary, non-UTF-8 and files larger than {} KiB.",
        MAX_BYTES >> 20,
        MAX_TIME.as_secs(),
        MAX_FILE >> 10,
    ))
}

// Keep a little context, but ensure even a match far into a long source line
// remains visible in a narrow pane. Escape all file text before adding markup.
fn snippet(line: &str, a: usize, b: usize) -> String {
    let line = &line[..b.max(line.trim_end().len())];
    let start = line[..a].char_indices().rev().nth(19).map_or(0, |(n, c)| {
        let start = n + c.len_utf8();
        let prefix = &line[start..a];
        // Avoid clipping just one letter from the first visible word.
        start
            + prefix
                .char_indices()
                .take(7)
                .find(|(_, c)| c.is_whitespace())
                .map_or(0, |(i, _)| i)
    });
    let end = line[b..]
        .char_indices()
        .nth(64)
        .map_or(line.len(), |(n, _)| n + b);
    let escape = |s: &str| glib::markup_escape_text(&s.replace(unsafe_char, " "));
    format!(
        "{}{}<span foreground=\"#031c10\" background=\"#86ee76\">{}</span>{}{}",
        if start > 0 { "…" } else { "" },
        escape(line[start..a].trim_start()),
        escape(&line[a..b]),
        escape(&line[b..end]),
        if end < line.len() { "…" } else { "" },
    )
}

// Traverse from the folder descriptor. Recheck each leaf before reading and
// after reading. Empty pseudo-files must never be treated as ordinary text.
fn read(base: &File, path: &str, remaining: &mut u64) -> Option<(String, Version)> {
    let handle = walk(base, Path::new(path)).ok()?;
    let meta = handle.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let version = Version::from(&meta);
    if meta.len() == 0 {
        return Some((String::new(), version));
    }
    if meta.len() > *remaining {
        *remaining = 0;
        return None;
    }
    let input = File::open(fd(&handle)).ok()?;
    let mut buffer = Vec::with_capacity(meta.len() as usize);
    *remaining -= meta.len();
    let bytes = input.take(meta.len()).read_to_end(&mut buffer).ok()?;
    if bytes as u64 != meta.len()
        || Version::from(&handle.metadata().ok()?) != version
        || buffer.contains(&0)
    {
        return None;
    }
    Some((String::from_utf8(buffer).ok()?, version))
}

pub(super) fn search(
    root: &Root,
    dir: &Path,
    hidden: bool,
    query: &str,
    patterns: &Patterns,
    token: Weak<()>,
) -> Result<(Vec<Entry>, String), String> {
    validate(query)?;
    let re = crate::find::literal(query).ok_or("Could not search that text.")?;
    let index = tree::Index::build(root, dir, hidden, token.clone())?;
    let folder = root.entry(dir)?;
    let mut hits = vec![];
    let mut scanned = 0;
    let mut skipped = index.skipped;
    let mut partial = index.incomplete();
    let mut candidates = 0;
    let mut remaining = MAX_BYTES;
    let start = Instant::now();
    'scan: for entry in &index.files {
        if token.strong_count() == 0 {
            return Err(CANCELLED.into());
        }
        if start.elapsed() >= MAX_TIME {
            partial = true;
            break;
        }
        if !patterns.accepts(&entry.lower) {
            continue;
        }
        if candidates == MAX_FILES || remaining == 0 {
            partial = true;
            break;
        }
        candidates += 1;
        let Some((text, version)) = read(&folder, &entry.name, &mut remaining) else {
            skipped += 1;
            partial |= remaining == 0;
            continue;
        };
        scanned += 1;
        // Match GtkTextBuffer's line separators. Treat a CRLF pair as one.
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n")
        } else {
            text
        };
        for (i, line) in text.split(['\n', '\r', '\u{2029}']).enumerate() {
            if i % 256 == 0 {
                if token.strong_count() == 0 {
                    return Err(CANCELLED.into());
                }
                if start.elapsed() >= MAX_TIME {
                    partial = true;
                    break 'scan;
                }
            }
            if line.is_empty() {
                continue;
            }
            let source = glib::GString::from(line);
            let Some((a, b)) = re
                .match_(source.as_gstr(), glib::RegexMatchFlags::empty())
                .ok()
                .and_then(|found| found.fetch_pos(0))
            else {
                continue;
            };
            if hits.len() == MAX_LINES {
                partial = true;
                break 'scan;
            }
            let mut item = entry.clone();
            item.hit = Some(Box::new(Hit {
                line: i + 1,
                version,
                snippet: snippet(line, a as usize, b as usize),
            }));
            hits.push(item);
        }
    }
    if token.strong_count() == 0 {
        return Err(CANCELLED.into());
    }
    let identity = |file: File| {
        file.metadata()
            .map(|m| (m.dev(), m.ino()))
            .map_err(|_| super::CHANGED)
    };
    if identity(root.entry(dir)?)? != identity(folder)? {
        return Err(super::CHANGED.into());
    }
    let mut status = format!(
        "{} {} · {scanned} {} searched",
        hits.len(),
        if hits.len() == 1 { "line" } else { "lines" },
        if scanned == 1 { "file" } else { "files" },
    );
    if partial {
        status.insert_str(0, "Partial · ");
    }
    if skipped > 0 {
        status.push_str(&format!(" · {skipped} skipped"));
    }
    Ok((hits, status))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snippets_escape_source_and_clip_both_sides_at_unicode_boundaries() {
        let prefix = format!("{} & <", "ó".repeat(50));
        let text = format!("{prefix}Łódź>\u{202e}{}", "é".repeat(100));
        let markup = snippet(&text, prefix.len(), prefix.len() + "Łódź".len());
        assert!(markup.contains("&amp; &lt;<span"));
        assert!(markup.contains(">Łódź</span>&gt; "));
        assert!(markup.starts_with('…') && markup.ends_with('…'));
    }
}
