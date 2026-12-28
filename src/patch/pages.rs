//! Index the whole selected file without asking GTK to shape a multi-megabyte
//! buffer. Rows use byte offsets into sanitized text. Very long lines get extra
//! display rows, but those breaks never change search or the original copy.
use super::{Ink, LINE_BYTES, VIEW_BYTES, VIEW_LINES, unsafe_char};
use gtk::glib;
use std::ops::Range;

const MAX_HITS: usize = 10_000;
const SEARCH_WINDOW: usize = 1024;
const EXCERPT_LINES: usize = 128;
const EXCERPT_BYTES: usize = 16 * 1024;
const BAD_RANGE: &str = "Select lines on the current diff page.";
const BODY_ONLY: &str = "Select added, removed or context lines inside one hunk.";
const MALFORMED: &str = "Cannot verify line numbers in this incomplete or malformed hunk.";
const TOO_LARGE: &str = "Select up to 128 complete lines and 16 KiB of diff text.";

// Each side advances independently. In particular a zero-length side denotes
// a gap, not a source line at position zero.
struct Side {
    start: u32,
    count: u32,
    seen: u32,
    selected: Option<(u32, u32)>,
}

impl Side {
    fn parse(field: &str, sign: char) -> Option<Self> {
        let digits = |s: &str| {
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse::<u32>().ok()
        };
        let s = field.strip_prefix(sign)?;
        let (start, count) = s.split_once(',').unwrap_or((s, "1"));
        let (start, count) = (digits(start)?, digits(count)?);
        if count > 0 && (start == 0 || start.checked_add(count - 1).is_none()) {
            return None;
        }
        Some(Self {
            start,
            count,
            seen: 0,
            selected: None,
        })
    }

    fn advance(&mut self, selected: bool) -> Result<(), &'static str> {
        if self.seen >= self.count {
            return Err(MALFORMED);
        }
        if selected {
            let n = self.start + self.seen;
            self.selected.get_or_insert((n, n)).1 = n;
        }
        self.seen += 1;
        Ok(())
    }

    fn label(&self, name: &str) -> Option<String> {
        let (first, last) = self.selected?;
        Some(if first == last {
            format!("{name} {first}")
        } else {
            format!("{name} {first}–{last}")
        })
    }
}

struct Row {
    bytes: Range<usize>,
    ink: Ink,
}

#[derive(Default)]
pub(super) struct Pages {
    text: String,
    rows: Vec<Row>,
    pub hunks: Vec<usize>,
    pub starts: Vec<usize>,
    pub controls: bool,
    pub split: bool,
}

impl Pages {
    pub fn new(raw: &str, headers: bool) -> Self {
        let mut doc = Pages::default();
        for line in raw.lines() {
            let ink = if line.starts_with("@@") {
                doc.hunks.push(doc.rows.len());
                Ink::Hunk
            } else if doc.hunks.is_empty() || line.starts_with('\\') {
                Ink::Header
            } else if line.starts_with('+') {
                Ink::Insert
            } else if line.starts_with('-') {
                Ink::Remove
            } else {
                Ink::Context
            };
            let mut start = doc.text.len();
            for c in line.chars() {
                let c = if unsafe_char(c) {
                    doc.controls = true;
                    '�'
                } else {
                    c
                };
                if doc.text.len() - start + c.len_utf8() > LINE_BYTES {
                    doc.rows.push(Row {
                        bytes: start..doc.text.len(),
                        ink,
                    });
                    doc.split = true;
                    start = doc.text.len();
                }
                doc.text.push(c);
            }
            doc.rows.push(Row {
                bytes: start..doc.text.len(),
                ink,
            });
            doc.text.push('\n');
        }
        doc.paginate(headers);
        doc
    }

    pub fn paginate(&mut self, headers: bool) {
        let first = if headers {
            0
        } else {
            self.hunks.first().copied().unwrap_or_default()
        };
        self.starts.clear();
        let mut used = 0;
        for (i, row) in self.rows.iter().enumerate().skip(first) {
            let len = row.bytes.len() + 1;
            if self
                .starts
                .last()
                .is_none_or(|&prev| i - prev >= VIEW_LINES || used + len > VIEW_BYTES)
            {
                self.starts.push(i);
                used = 0;
            }
            used += len;
        }
    }

    pub fn page(&self, row: usize) -> usize {
        self.starts.partition_point(|&r| r <= row).saturating_sub(1)
    }

    pub fn hunk(&self, row: usize) -> usize {
        self.hunks.partition_point(|&r| r <= row).saturating_sub(1)
    }

    pub fn location(&self, index: usize) -> Option<String> {
        let header = &self.text[self.rows[*self.hunks.get(index)?].bytes.clone()];
        let mut parts = header.strip_prefix("@@ ")?.split_ascii_whitespace();
        let mut first = |sign| {
            parts
                .next()?
                .strip_prefix(sign)?
                .split(',')
                .next()?
                .parse::<u32>()
                .ok()
        };
        Some(format!("−{}  +{}", first('-')?, first('+')?))
    }

    /// GTK row numbers are local to the visible page. Work on the sanitized
    /// source itself so selecting *any* display segment quotes its whole line,
    /// including when a page boundary splits a long line.
    pub(super) fn excerpt(
        &self,
        page: usize,
        first: usize,
        last: usize,
    ) -> Result<(String, String), &'static str> {
        let &base = self.starts.get(page).ok_or(BAD_RANGE)?;
        let end = self
            .starts
            .get(page + 1)
            .copied()
            .unwrap_or(self.rows.len());
        if first > last || last >= end - base {
            return Err(BAD_RANGE);
        }
        let (first, last) = (base + first, base + last);
        let hunk = self.hunk(first);
        if self.hunk(last) != hunk
            || [first, last]
                .iter()
                .any(|&r| matches!(self.rows[r].ink, Ink::Header | Ink::Hunk))
        {
            return Err(BODY_ONLY);
        }
        let start = self.rows[*self.hunks.get(hunk).ok_or(BODY_ONLY)?]
            .bytes
            .start;
        let stop = self
            .hunks
            .get(hunk + 1)
            .map_or(self.text.len(), |&r| self.rows[r].bytes.start);
        let mut lines = self.text[start..stop].split_terminator('\n');
        let header = lines.next().ok_or(MALFORMED)?;
        let mut fields = header
            .strip_prefix("@@ ")
            .ok_or(MALFORMED)?
            .split_ascii_whitespace();
        let mut side = |sign| {
            fields
                .next()
                .and_then(|s| Side::parse(s, sign))
                .ok_or(MALFORMED)
        };
        let mut old = side('-')?;
        let mut new = side('+')?;
        if fields.next() != Some("@@") {
            return Err(MALFORMED);
        }

        // Check the whole hunk, including lines beyond the requested range.
        // A missing or extra line can make even plausible anchors misleading.
        let mut offset = start + header.len() + 1;
        let mut count = 0;
        let mut text = String::new();
        let mut can_mark_eof = false;
        for line in lines {
            let next = offset + line.len() + 1;
            let selected =
                offset <= self.rows[last].bytes.start && next > self.rows[first].bytes.start;
            offset = next;
            if line == "\\ No newline at end of file" && can_mark_eof {
                can_mark_eof = false;
                continue;
            }
            let (before, after) = match line.as_bytes().first() {
                Some(b'-') => (true, false),
                Some(b'+') => (false, true),
                Some(b' ') => (true, true),
                _ => return Err(MALFORMED),
            };
            if before {
                old.advance(selected)?;
            }
            if after {
                new.advance(selected)?;
            }
            can_mark_eof = (!before || old.seen == old.count) && (!after || new.seen == new.count);
            if selected {
                count += 1;
                if count > EXCERPT_LINES
                    || text.len() + usize::from(count > 1) + line.len() > EXCERPT_BYTES
                {
                    return Err(TOO_LARGE);
                }
                if count > 1 {
                    text.push('\n');
                }
                text.push_str(line);
            }
        }
        if old.seen != old.count || new.seen != new.count {
            return Err(MALFORMED);
        }
        let label = match (old.label("old"), new.label("new")) {
            (Some(a), Some(b)) => format!("{a} · {b}"),
            (Some(s), None) | (None, Some(s)) => s,
            (None, None) => return Err(BODY_ONLY),
        };
        Ok((label, text))
    }

    pub fn display(&self, page: usize) -> Display {
        let mut shown = Display::default();
        let start = self.starts[page];
        let end = self
            .starts
            .get(page + 1)
            .copied()
            .unwrap_or(self.rows.len());
        for (i, row) in self.rows[start..end].iter().enumerate() {
            if let Some((last, _, until)) = shown.bands.last_mut()
                && *last == row.ink
            {
                *until += 1;
            } else {
                shown.bands.push((row.ink, i as i32, i as i32 + 1));
            }
            shown.text.push_str(&self.text[row.bytes.clone()]);
            shown.text.push('\n');
        }
        shown
    }

    pub fn find(&self, term: &str) -> Matches {
        let mut hits = Matches::default();
        let Some(regex) = crate::find::literal(term) else {
            return hits;
        };
        let Some(first) = self.starts.first() else {
            return hits;
        };
        // GRegex validates UTF-8 again on each next(). Restrict that work
        // to small windows with enough lookahead for a case-insensitive
        // literal, even if its matched characters use more bytes.
        let overlap = 4 * term.chars().count();
        let mut offset = self.rows[*first].bytes.start;
        while offset < self.text.len() {
            let mut boundary = (offset + SEARCH_WINDOW).min(self.text.len());
            while !self.text.is_char_boundary(boundary) {
                boundary -= 1;
            }
            let mut end = (boundary + overlap).min(self.text.len());
            while !self.text.is_char_boundary(end) {
                end += 1;
            }
            let s = glib::GString::from(&self.text[offset..end]);
            let Ok(found) = regex.match_(s.as_gstr(), glib::RegexMatchFlags::empty()) else {
                break;
            };
            let mut next = boundary;
            while found.matches() {
                let Some((a, b)) = found.fetch_pos(0) else {
                    break;
                };
                let start = offset + a as usize;
                let stop = offset + b as usize;
                if start >= boundary {
                    break;
                }
                if hits.ranges.len() == MAX_HITS {
                    hits.more = true;
                    return hits;
                }
                hits.ranges.push(start..stop);
                next = next.max(stop);
                if !found.next().unwrap_or(false) {
                    break;
                }
            }
            offset = next;
        }
        hits
    }

    pub fn row(&self, offset: usize) -> usize {
        self.rows
            .partition_point(|r| r.bytes.start <= offset)
            .saturating_sub(1)
    }

    /// Convert one match into per-row GTK byte positions, allowing even a
    /// hit split across two windows to be highlighted on both sides.
    pub fn segments(
        &self,
        page: usize,
        hit: &Range<usize>,
    ) -> impl Iterator<Item = (i32, i32, i32)> + '_ {
        let start = self.starts[page];
        let end = self
            .starts
            .get(page + 1)
            .copied()
            .unwrap_or(self.rows.len());
        let hit = hit.clone();
        (start.max(self.row(hit.start))..end.min(self.row(hit.end) + 1)).filter_map(move |i| {
            let r = &self.rows[i].bytes;
            let a = hit.start.max(r.start);
            let b = hit.end.min(r.end);
            (a < b).then(|| {
                (
                    (i - start) as i32,
                    (a - r.start) as i32,
                    (b - r.start) as i32,
                )
            })
        })
    }
}

#[derive(Default)]
pub(super) struct Matches {
    pub ranges: Vec<Range<usize>>,
    pub more: bool,
}

#[derive(Default)]
pub(super) struct Display {
    pub text: String,
    pub bands: Vec<(Ink, i32, i32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_tracks_both_sides_with_and_without_file_headers() {
        let mut p = Pages::new(
            "--- a/code\n+++ b/code\n@@ -17,3 +18,4 @@ fn main()\n begin\n-old\n+new\n+extra\n end\n@@ -40 +41 @@\n--- option\n+++ option\n",
            false,
        );
        assert_eq!(
            p.excerpt(0, 1, 5).unwrap(),
            (
                "old 17–19 · new 18–21".into(),
                " begin\n-old\n+new\n+extra\n end".into()
            )
        );
        assert_eq!(p.excerpt(0, 2, 2).unwrap().0, "old 18");
        assert_eq!(p.excerpt(0, 3, 4).unwrap().0, "new 19–20");
        assert_eq!(p.excerpt(0, 5, 5).unwrap().0, "old 19 · new 21");
        assert_eq!(p.excerpt(0, 7, 8).unwrap().1, "--- option\n+++ option");
        assert_eq!(p.excerpt(0, 5, 7), Err(BODY_ONLY));
        assert_eq!(p.excerpt(0, 0, 1), Err(BODY_ONLY));
        p.paginate(true);
        assert_eq!(p.excerpt(0, 0, 0), Err(BODY_ONLY));
        assert_eq!(p.excerpt(0, 7, 7).unwrap().0, "old 19 · new 21");
        assert_eq!(p.excerpt(0, 9, 10).unwrap().0, "old 40 · new 41");
    }

    #[test]
    fn eof_markers_never_take_a_line_number_or_leak_into_the_quote() {
        let p = Pages::new(
            "@@ -7 +8 @@\r\n-before\r\n\\ No newline at end of file\r\n+\tŁódź\u{202e}\x1b \r\n\\ No newline at end of file",
            false,
        );
        assert_eq!(
            p.excerpt(0, 1, 3).unwrap(),
            ("old 7 · new 8".into(), "-before\n+\tŁódź�� ".into())
        );
        assert_eq!(p.excerpt(0, 2, 2), Err(BODY_ONLY));
        assert_eq!(p.excerpt(0, 3, 3).unwrap().0, "new 8");
        assert_eq!(
            Pages::new("@@ -9 +0,0 @@\n-", false)
                .excerpt(0, 1, 1)
                .unwrap(),
            ("old 9".into(), "-".into())
        );
    }

    #[test]
    fn selection_in_a_continuation_quotes_the_full_line_once_across_pages() {
        let long = format!("+{}猫Łódź", "z".repeat(LINE_BYTES - 3));
        let diff = format!(
            "@@ -0,0 +1,{VIEW_LINES} @@\n{}{long}\n+after",
            "+x\n".repeat(VIEW_LINES - 2)
        );
        let p = Pages::new(&diff, false);
        let tail = p.excerpt(1, 0, 0).unwrap();
        assert_eq!(tail.0, format!("new {}", VIEW_LINES - 1));
        assert_eq!(tail.1, long);
        assert_eq!(p.excerpt(0, VIEW_LINES - 1, VIEW_LINES - 1).unwrap(), tail);
        assert_eq!(p.excerpt(1, 0, 1).unwrap().1, format!("{long}\n+after"));
        assert_eq!(p.excerpt(1, 1, 1).unwrap().0, format!("new {VIEW_LINES}"));
        assert_eq!(p.excerpt(0, VIEW_LINES - 1, VIEW_LINES), Err(BAD_RANGE));
    }

    #[test]
    fn malformed_hunks_never_supply_invented_coordinates() {
        for raw in [
            "@@@ -1 -1 +1 @@@\n-old\n+new",
            "@@ -1 +1\n-old\n+new",
            "@@ -0 +1 @@\n-old\n+new",
            "@@ -1 +1,2 @@\n-old\n+new",
            "@@ -1 +1 @@\n-old\n+new\n+extra",
            "@@ -1 +1 @@\n-old\n\\ unexpected\n+new",
            "@@ -1,2 +1 @@\n-old\n\\ No newline at end of file\n-other\n+new",
            "@@ -4294967295,2 +1 @@\n-old\n-other\n+new",
            "@@ -1 ++1 @@\n-old\n+new",
            "@@ -1,2 +1,2 @@\n-old\n+new\nunmarked",
        ] {
            assert_eq!(
                Pages::new(raw, false).excerpt(0, 1, 1),
                Err(MALFORMED),
                "{raw}"
            );
        }
    }

    #[test]
    fn bad_or_oversized_excerpts_fail_without_truncating() {
        let n = EXCERPT_LINES + 1;
        let raw = format!("@@ -0,0 +1,{n} @@\n{}", "+x\n".repeat(n));
        let p = Pages::new(&raw, false);
        assert_eq!(
            p.excerpt(0, 1, EXCERPT_LINES).unwrap().1.lines().count(),
            EXCERPT_LINES
        );
        assert_eq!(p.excerpt(0, 1, n), Err(TOO_LARGE));
        assert_eq!(p.excerpt(0, 2, 1), Err(BAD_RANGE));
        assert_eq!(p.excerpt(0, 1, usize::MAX), Err(BAD_RANGE));
        assert_eq!(p.excerpt(usize::MAX, 0, 0), Err(BAD_RANGE));
        let long = format!("@@ -0,0 +1 @@\n+{}", "x".repeat(EXCERPT_BYTES));
        assert_eq!(Pages::new(&long, false).excerpt(0, 2, 2), Err(TOO_LARGE));
    }

    #[test]
    fn search_follows_hunks_beyond_the_first_page_and_respects_headers() {
        let header = "diff --git a/button.rs b/button.rs\n";
        let body = format!(
            "@@ -1 +1,3000 @@\n-previous\n{}@@ -40,2 +3039,2 @@ fn change()\n-after\n+Łódź.[42]\n",
            "+one\n".repeat(3000)
        );
        let mut pages = Pages::new(&format!("{header}{body}"), false);
        assert_eq!(pages.starts, [1, VIEW_LINES + 1]);
        assert_eq!(pages.location(1).as_deref(), Some("−40  +3039"));
        assert!(pages.find("button.rs").ranges.is_empty());
        let hits = pages.find("łÓDŹ.[42]").ranges;
        assert_eq!(hits.len(), 1);
        let row = pages.row(hits[0].start);
        assert_eq!((pages.page(row), pages.hunk(row)), (1, 1));
        assert_eq!(
            pages.segments(1, &hits[0]).collect::<Vec<_>>(),
            [(504, 1, 13)]
        );
        let all = pages.display(0).text + &pages.display(1).text;
        assert_eq!(all, body);
        pages.paginate(true);
        assert_eq!(pages.find("button.rs").ranges.len(), 2);
        assert!(pages.display(0).text.starts_with(header));
    }

    #[test]
    fn unicode_hits_cross_soft_breaks_and_page_boundaries() {
        let raw = format!(
            "@@ -0,0 +1 @@\n{}+{}Łódź",
            "+z\n".repeat(VIEW_LINES - 2),
            "a".repeat(LINE_BYTES - 3)
        );
        let p = Pages::new(&raw, false);
        assert!(p.split);
        let hits = p.find("łÓDŹ").ranges;
        assert_eq!(hits.len(), 1);
        assert_eq!(
            p.segments(0, &hits[0]).collect::<Vec<_>>(),
            [(2499, 4094, 4096)]
        );
        assert_eq!(p.segments(1, &hits[0]).collect::<Vec<_>>(), [(0, 0, 5)]);
    }

    #[test]
    fn case_insensitive_overlap_is_counted_once() {
        let text = format!("{}ŻÓŁW żółw", "a".repeat(SEARCH_WINDOW - 2));
        let p = Pages::new(&text, false);
        assert_eq!(
            p.find("żółw").ranges,
            [
                SEARCH_WINDOW - 2..SEARCH_WINDOW + 5,
                SEARCH_WINDOW + 6..SEARCH_WINDOW + 13
            ]
        );
    }

    #[test]
    fn sanitized_pages_keep_every_byte_under_layout_bounds() {
        let raw = format!("@@ -0 +1 @@\n+{}tail", "\x1b".repeat(VIEW_BYTES * 2));
        let p = Pages::new(&raw, false);
        assert!(p.split && p.controls);
        let mut text = String::new();
        for i in 0..p.starts.len() {
            let page = p.display(i);
            assert!(page.text.len() <= VIEW_BYTES && page.text.lines().count() <= VIEW_LINES);
            text.push_str(&page.text);
        }
        assert_eq!(
            text.replace('\n', ""),
            raw.replace('\n', "").replace('\x1b', "�")
        );
        assert_eq!(p.find("tAiL").ranges.len(), 1);
        let hits = p.find("�");
        assert!(hits.more && hits.ranges.len() == MAX_HITS);
    }
}
