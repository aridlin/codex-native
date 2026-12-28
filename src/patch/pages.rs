//! Index the whole selected file without asking GTK to shape a multi-megabyte
//! buffer. Rows use byte offsets into sanitized text. Very long lines get extra
//! display rows, but those breaks never change search or the original copy.
use super::{Ink, LINE_BYTES, VIEW_BYTES, VIEW_LINES, unsafe_char};
use gtk::glib;
use std::ops::Range;

const MAX_HITS: usize = 10_000;
const SEARCH_WINDOW: usize = 1024;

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
