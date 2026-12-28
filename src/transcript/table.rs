//! Pipe tables in completed assistant messages. Keep the original Markdown
//! in the reply for Copy and Canvas, and expose real text to GTK Find.
use super::{Block, CODE, escaped, media, selectable};
use crate::{Event, emit};
use gtk::{gio, glib, prelude::*};
use std::path::PathBuf;

// Bound native widget allocation. Oversized input stays readable as prose.
const MAX_COLUMNS: usize = 24;
const MAX_CELLS: usize = 640;
const MAX_LINE: usize = 16 * 1024;

#[derive(Debug, PartialEq, Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, PartialEq)]
pub(super) struct Table<'a> {
    align: Vec<Align>,
    rows: Vec<Vec<&'a str>>,
}

fn ticks(s: &str) -> usize {
    s.bytes().take_while(|b| *b == b'`').count()
}

// Only a matching run of backticks protects pipes. A literal unmatched
// backtick must not swallow the rest of the line.
fn code_end(s: &str, width: usize) -> Option<usize> {
    let mut at = width;
    while let Some(i) = s[at..].find('`') {
        at += i;
        let n = ticks(&s[at..]);
        at += n;
        if n == width {
            return Some(at);
        }
    }
    None
}

fn cells(line: &str) -> Option<Vec<&str>> {
    if line.len() > MAX_LINE || !line.contains('|') {
        return None;
    }
    let line = line.trim();
    let mut start = usize::from(line.starts_with('|'));
    let mut pos = start;
    let mut out = Vec::new();
    while pos < line.len() {
        match line.as_bytes()[pos] {
            b'\\' => pos += 2,
            b'`' => {
                let s = &line[pos..];
                let width = ticks(s);
                pos += code_end(s, width).unwrap_or(width);
            }
            b'|' => {
                if out.len() == MAX_COLUMNS {
                    return None;
                }
                out.push(line[start..pos].trim());
                pos += 1;
                start = pos;
            }
            _ => pos += 1,
        }
    }
    if start == 0 {
        return None;
    }
    if start < line.len() {
        out.push(line[start..].trim());
    }
    (1..=MAX_COLUMNS).contains(&out.len()).then_some(out)
}

fn alignment(raw: &str) -> Option<Align> {
    let inner = raw.strip_prefix(':').unwrap_or(raw);
    let rule = inner.strip_suffix(':').unwrap_or(inner);
    if rule.is_empty() || !rule.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (raw.starts_with(':'), raw.ends_with(':')) {
        (true, true) => Align::Center,
        (false, true) => Align::Right,
        _ => Align::Left,
    })
}

fn line(s: &str) -> (&str, &str) {
    s.split_once('\n').unwrap_or((s, ""))
}

// Called only for text outside fences. A header and a matching alignment
// row are both required, so commands and isolated prose pipes pass through.
pub(super) fn split<'a>(text: &'a str, out: &mut Vec<Block<'a>>) {
    let mut rest = text;
    let mut prose = text;
    let mut budget = MAX_CELLS;
    while !rest.is_empty() {
        let start = rest;
        let (header, next) = line(rest);
        rest = next;
        if !header.contains('|') {
            continue;
        }
        let (rule, body) = line(next);
        if !rule.contains('-')
            || !rule
                .trim()
                .bytes()
                .all(|b| matches!(b, b'|' | b':' | b'-' | b' ' | b'\t'))
        {
            continue;
        }
        let Some(align) =
            cells(rule).and_then(|v| v.into_iter().map(alignment).collect::<Option<Vec<_>>>())
        else {
            continue;
        };
        let Some(header) = cells(header).filter(|v| v.len() == align.len()) else {
            continue;
        };
        let mut rows = vec![header];
        rest = body;
        while !rest.is_empty() {
            let (raw, next) = line(rest);
            let Some(mut row) = cells(raw) else {
                break;
            };
            // Do not discard extra text or mistake an ordinary short line for a row.
            if row.len() > align.len()
                || (row.len() < align.len()
                    && !raw.trim().starts_with('|')
                    && !raw.trim().ends_with('|'))
            {
                break;
            }
            row.resize(align.len(), "");
            rows.push(row);
            rest = next;
            if rows.len() * align.len() > budget {
                break;
            }
        }
        let Some(left) = budget.checked_sub(rows.len() * align.len()) else {
            break;
        };
        budget = left;
        if start.len() < prose.len() {
            out.push(Block::Text(&prose[..prose.len() - start.len()]));
        }
        out.push(Block::Table(Table { align, rows }));
        prose = rest;
    }
    if !prose.is_empty() {
        out.push(Block::Text(prose));
    }
}

fn link(s: &str) -> Option<(&str, &str, &str)> {
    let s = s.strip_prefix('[')?;
    let end = s.find(['[', ']']).filter(|n| *n > 0)?;
    let label = &s[..end];
    let tail = s[end..].strip_prefix("](")?;
    let mut depth = 0;
    for (pos, c) in tail.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => {
                let href = &tail[..pos];
                let href = href.split_once(" \"").map_or(href, |(url, _)| url);
                return Some((label, href.trim_matches(['<', '>']), &tail[pos + 1..]));
            }
            ')' => depth -= 1,
            _ => (),
        }
    }
    None
}

struct Inline<'a> {
    context: &'a media::Context,
    files: Vec<(String, PathBuf)>,
}

impl Inline<'_> {
    fn address(&mut self, raw: &str) -> Option<String> {
        if raw.len() > 4096 || raw.chars().any(char::is_control) {
            return None;
        }
        if raw.starts_with("https://") || raw.starts_with("http://") {
            let uri = glib::Uri::parse(raw, glib::UriFlags::empty()).ok()?;
            return (uri.host().is_some_and(|s| !s.is_empty())
                && uri.userinfo().is_none()
                && !raw.chars().any(char::is_whitespace))
            .then(|| raw.into());
        }
        // Match normal local previews, including the no-files boundary for
        // imported ChatGPT history. Nothing is loaded when laying out a table.
        self.context.tx.as_ref()?;
        let path = media::local(self.context.cwd.as_deref()?, raw)?;
        let uri = gio::File::for_path(&path).uri().to_string();
        self.files.push((uri.clone(), path));
        Some(uri)
    }

    fn markup(&mut self, mut s: &str, depth: u8, links: bool) -> String {
        if depth > 4 {
            return escaped(s).into();
        }
        let mut out = String::new();
        while let Some(pos) = s.find(['\\', '`', '*', '[', '~']) {
            out.push_str(&escaped(&s[..pos]));
            s = &s[pos..];
            let marker = s.as_bytes()[0];
            if marker == b'\\' && s[1..].starts_with(['\\', '|', '`', '*', '[', ']', '~']) {
                out.push_str(&s[1..2]);
                s = &s[2..];
                continue;
            }
            if marker == b'`' {
                let width = ticks(s);
                if let Some(end) = code_end(s, width) {
                    out.push_str(CODE);
                    out.push_str(&escaped(&s[width..end - width].replace("\\|", "|")));
                    out.push_str("</span>");
                    s = &s[end..];
                } else {
                    out.push_str(&s[..width]);
                    s = &s[width..];
                }
                continue;
            }
            if links
                && marker == b'['
                && let Some((caption, href, tail)) = link(s)
                && let Some(url) = self.address(href)
            {
                let target = escaped(&url);
                let caption = self.markup(caption, depth + 1, false);
                out.push_str(&format!(
                    "<a href=\"{target}\" title=\"{target}\">{caption}</a>"
                ));
                s = tail;
                continue;
            }
            let style = if s.starts_with("**") {
                Some(("**", "b"))
            } else if s.starts_with("~~") {
                Some(("~~", "s"))
            } else if marker == b'*' {
                Some(("*", "i"))
            } else {
                None
            };
            if let Some((delimiter, tag)) = style
                && let Some((inner, tail)) = s[delimiter.len()..].split_once(delimiter)
                && !inner.trim().is_empty()
                && inner.trim() == inner
            {
                let value = self.markup(inner, depth + 1, links);
                out.push_str(&format!("<{tag}>{value}</{tag}>"));
                s = tail;
                continue;
            }
            out.push(char::from(marker));
            s = &s[1..];
        }
        out.push_str(&escaped(s));
        out
    }
}

fn cell(context: &media::Context, text: &str, align: Align) -> gtk::Label {
    let label = selectable("table-cell");
    label.set_yalign(0.);
    label.set_xalign(match align {
        Align::Left => 0.,
        Align::Center => 0.5,
        Align::Right => 1.,
    });
    label.set_justify(match align {
        Align::Left => gtk::Justification::Left,
        Align::Center => gtk::Justification::Center,
        Align::Right => gtk::Justification::Right,
    });
    let mut rich = Inline {
        context,
        files: Vec::new(),
    };
    label.set_markup(&rich.markup(text, 0, true));
    if !rich.files.is_empty()
        && let Some(tx) = context.tx.clone()
    {
        let files = rich.files;
        label.connect_activate_link(move |_, uri| {
            if let Some((_, path)) = files.iter().find(|(target, _)| target == uri) {
                emit(&tx, Event::Preview(path.clone()));
                glib::Propagation::Stop
            } else if uri.starts_with("https://") || uri.starts_with("http://") {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
    }
    label
}

// Ctrl+F owns vertical centering. Its temporary highlight also exposes
// an offscreen column without moving the rest of the conversation sideways.
fn follow_search(label: &gtk::Label, scroll: &gtk::ScrolledWindow) {
    let weak = scroll.downgrade();
    label.connect_attributes_notify(move |label| {
        if label.attributes().is_some()
            && label.is_mapped()
            && let Some(scroll) = weak.upgrade()
            && let Some(rect) = label.compute_bounds(&scroll)
        {
            let horiz = scroll.hadjustment();
            let start = horiz.value() + f64::from(rect.x());
            horiz.clamp_page(start, start + f64::from(rect.width()));
        }
    });
}

impl Table<'_> {
    pub(super) fn append(self, body: &gtk::Box, context: &media::Context) {
        use gtk::accessible::Relation;
        let grid = gtk::Grid::builder()
            .column_spacing(1)
            .row_spacing(1)
            .build();
        grid.add_css_class("md-table");
        grid.set_accessible_role(gtk::AccessibleRole::Table);
        grid.update_relation(&[
            Relation::ColCount(self.align.len() as i32),
            Relation::RowCount(self.rows.len() as i32),
        ]);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        // A separate scrollbar reserves its height in the transcript. GTK's
        // internal horizontal bar can otherwise cover the last wrapped row.
        let stack = gtk::Box::new(gtk::Orientation::Vertical, 0);
        stack.add_css_class("table-window");
        stack.append(&scroll);
        let adjustment = scroll.hadjustment();
        let bar = gtk::Scrollbar::new(gtk::Orientation::Horizontal, Some(&adjustment));
        bar.set_visible(false);
        stack.append(&bar);
        let weak = bar.downgrade();
        adjustment.connect_changed(move |a| {
            if let Some(bar) = weak.upgrade() {
                bar.set_visible(a.upper() > a.page_size() + 1.);
            }
        });
        for (r, row) in self.rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                let label = cell(context, text, self.align[c]);
                if r == 0 {
                    label.add_css_class("table-heading");
                    label.set_accessible_role(gtk::AccessibleRole::ColumnHeader);
                } else {
                    label.set_accessible_role(gtk::AccessibleRole::Cell);
                    if r % 2 == 0 {
                        label.add_css_class("table-stripe");
                    }
                }
                label.update_relation(&[
                    Relation::ColIndex((c + 1) as i32),
                    Relation::RowIndex((r + 1) as i32),
                ]);
                // Prefer a wrap before horizontal scrolling. Base widths on
                // rendered text so a long link target cannot inflate a column.
                let length = label.text().chars().count();
                label.set_width_chars(length.clamp(3, 18) as i32);
                label.set_max_width_chars(40);
                label.set_hexpand(true);
                follow_search(&label, &scroll);
                grid.attach(&label, c as i32, r as i32, 1, 1);
            }
        }
        // A small halftone registration mark, clear of selectable text.
        let frame = gtk::Overlay::new();
        frame.set_child(Some(&stack));
        let dots = gtk::DrawingArea::builder()
            .content_width(33)
            .content_height(6)
            .margin_end(4)
            .margin_top(5)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .can_target(false)
            .build();
        dots.set_draw_func(|_, ctx, _, _| {
            ctx.set_source_rgba(0.525, 0.933, 0.463, 0.68);
            for y in 0..3 {
                for x in (4 * y..16).step_by(2) {
                    ctx.rectangle(f64::from(2 * x + y % 2), f64::from(2 * y), 1., 1.);
                }
            }
            let _ = ctx.fill();
        });
        frame.add_overlay(&dots);
        body.append(&frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::blocks;

    #[test]
    fn tables_keep_surrounding_text_and_column_alignment() {
        let text = "Overview\r\n\r\nA | B | C\r\n:--- | :--: | ---:\r\n| one | two | three |\r\n| four ||\r\nNext paragraph";
        assert_eq!(
            blocks(text),
            vec![
                Block::Text("Overview\r\n\r\n"),
                Block::Table(Table {
                    align: vec![Align::Left, Align::Center, Align::Right],
                    rows: vec![
                        vec!["A", "B", "C"],
                        vec!["one", "two", "three"],
                        vec!["four", "", ""]
                    ],
                }),
                Block::Text("Next paragraph"),
            ]
        );
    }

    #[test]
    fn pipes_and_backtick_runs_do_not_split_a_cell() {
        let row = r"| α\|β | `a | b` | ``path `x|y` here`` | a\\| trailing |";
        assert_eq!(
            cells(row).unwrap(),
            [
                r"α\|β",
                "`a | b`",
                "``path `x|y` here``",
                r"a\\",
                "trailing"
            ]
        );
        assert_eq!(
            cells("unclosed `code | last").unwrap(),
            ["unclosed `code", "last"]
        );
        assert!(cells(r"`a|b` and x\|y").is_none());
        assert_eq!(cells("||wide| |").unwrap(), ["", "wide", ""]);
    }

    #[test]
    fn prose_and_fenced_code_stay_out_of_tables() {
        for text in [
            "grep abc | sort\nordinary prose",
            "A | B\n---\ntext",
            "A | B\n-- | -- | --",
            "one | two\n:--|:-x:",
            "a | b\n::---|---",
            "a | b\n:|:",
            "`a | b`\n---|---",
        ] {
            assert_eq!(blocks(text), [Block::Text(text)]);
        }
        let text = "```markdown\nA | B\n---|---\n1 | 2\n```";
        assert_eq!(
            blocks(text),
            [Block::Code("markdown", "A | B\n---|---\n1 | 2\n")]
        );
        let text = "| One |\n| - |\n| 1 |\n\nA | B\n- | -\nX | Y\nnot | a | row";
        assert!(matches!(
            blocks(text).as_slice(),
            [
                Block::Table(_),
                Block::Text("\n"),
                Block::Table(_),
                Block::Text("not | a | row")
            ]
        ));
    }

    #[test]
    fn markup_is_escaped_and_links_respect_the_media_boundary() {
        let context = media::Context::default();
        let mut rich = Inline {
            context: &context,
            files: Vec::new(),
        };
        let html = rich.markup(r"**A** \| `x\|y` ``a `b|c` d`` *ok* ~~no~~ <b> &", 0, true);
        let (_, plain, _) = gtk::pango::parse_markup(&html, '\0').unwrap();
        assert_eq!(plain.as_str(), "A | x|y a `b|c` d ok no <b> &");
        assert!(html.contains("<b>A</b>"));
        assert!(html.contains("<i>ok</i>"));
        assert!(html.contains("<s>no</s>"));
        assert!(
            rich.markup("`[text](https://example.test)`", 0, true)
                .contains("[text]")
        );
        let link = rich.markup("[**Site**](https://example.test/a(b)?x=1&y=2)", 0, true);
        assert!(link.contains(r#"href="https://example.test/a(b)?x=1&amp;y=2""#));
        assert!(link.contains("><b>Site</b></a>"));
        for raw in [
            "[file](notes.pdf)",
            "[file](file:///tmp/test)",
            "[bad](javascript:test)",
            "[bad](https://user:pass@host.test)",
        ] {
            assert!(!rich.markup(raw, 0, true).contains("<a "));
        }
        assert!(rich.files.is_empty());
    }

    #[test]
    fn oversized_tables_fall_back_without_losing_content() {
        let text = format!("A | B\n- | -\n{}", "x | y\n".repeat(MAX_CELLS));
        assert_eq!(blocks(&text), [Block::Text(&text)]);
    }
}
