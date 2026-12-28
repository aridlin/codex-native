//! A diff is a document, never a set of filesystem instructions. File names
//! are inert labels, including absolute paths, URLs and traversal components.
use crate::{icons, syntax, ui};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILES: usize = 512;
const MAX_LINES: usize = 50_000;
// Bound GTK layout and tag work independently of the full, copyable patch.
const VIEW_LINES: usize = 2500;
const VIEW_BYTES: usize = 192 * 1024;
const LINE_BYTES: usize = 4096;

pub struct Review {
    source: String,
    files: Vec<File>,
}
struct File {
    name: String,
    status: &'static str,
    range: Range<usize>,
    added: usize,
    removed: usize,
}

fn unsafe_char(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c,'\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn label(path: &str) -> String {
    let path = path.trim_matches('"');
    let mut name = path
        .chars()
        .take(512)
        .map(|c| {
            if unsafe_char(c) || c == '\t' {
                '�'
            } else {
                c
            }
        })
        .collect::<String>();
    if path.chars().nth(512).is_some() {
        name.push('…');
    }
    if name.is_empty() {
        "Changes".into()
    } else {
        name
    }
}

fn header<'a>(file: &'a str, prefix: &str) -> &'a str {
    let name = file.split('\t').next().unwrap_or(file).trim_matches('"');
    name.strip_prefix(prefix).unwrap_or(name)
}

// Track both sides to distinguish adjacent unified file headers from actual
// code beginning with "-- " and "++ " inside the previous hunk.
fn span(line: &str) -> Option<(usize, usize)> {
    let mut words = line.strip_prefix("@@ ")?.split_ascii_whitespace();
    let mut length = |prefix| {
        let field = words.next()?.strip_prefix(prefix)?;
        match field.split_once(',') {
            Some((_, n)) => n.parse().ok(),
            None => Some(1),
        }
    };
    Some((length('-')?, length('+')?))
}
fn sections(text: &str) -> Result<Vec<usize>, &'static str> {
    let git = text.lines().any(|line| line.starts_with("diff --git "));
    let mut starts = Vec::new();
    let mut offset = 0;
    let mut remaining = (0usize, 0usize);
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        if index >= MAX_LINES {
            return Err("This patch exceeds the 50,000-line review limit.");
        }
        let line = raw.trim_end_matches(['\r', '\n']);
        let next = offset + raw.len();
        let boundary = if git {
            line.starts_with("diff --git ")
        } else {
            remaining == (0, 0) && line.starts_with("--- ") && text[next..].starts_with("+++ ")
        };
        if boundary {
            if starts.len() >= MAX_FILES {
                return Err("This patch exceeds the 512-file review limit.");
            }
            starts.push(offset);
        } else if !git {
            if let Some(size) = span(line) {
                remaining = size;
            } else if !line.starts_with('\\') {
                if !line.starts_with('+') {
                    remaining.0 = remaining.0.saturating_sub(1);
                }
                if !line.starts_with('-') {
                    remaining.1 = remaining.1.saturating_sub(1);
                }
            }
        }
        offset = next;
    }
    if starts.is_empty() {
        if text.lines().any(|s| s.starts_with("@@")) {
            starts.push(0);
        } else {
            return Err("No unified file changes to review.");
        }
    }
    starts.push(text.len());
    Ok(starts)
}

fn describe(source: &str, range: Range<usize>) -> File {
    let mut name = "";
    let mut status = "Modified";
    let mut body = false;
    let (mut added, mut removed) = (0, 0);
    for line in source[range.clone()].lines() {
        if line.starts_with("@@") {
            body = true;
        }
        if body {
            if line.starts_with('+') {
                added += 1;
            }
            if line.starts_with('-') {
                removed += 1;
            }
        } else if let Some(pair) = line.strip_prefix("diff --git ") {
            let pair = pair.trim_matches('"');
            name = pair
                .rsplit_once(" b/")
                .or_else(|| pair.rsplit_once(" \"b/"))
                .map_or(pair, |(_, to)| to);
        } else if let Some(file) = line.strip_prefix("--- ") {
            let path = header(file, "a/");
            if path == "/dev/null" {
                status = "Added";
            } else {
                name = path;
            }
        } else if let Some(file) = line.strip_prefix("+++ ") {
            let path = header(file, "b/");
            if path == "/dev/null" {
                status = "Deleted";
            } else {
                name = path;
            }
        } else if let Some(file) = line.strip_prefix("rename to ") {
            status = "Renamed";
            name = file;
        } else if let Some(file) = line.strip_prefix("copy to ") {
            status = "Copied";
            name = file;
        } else if line.starts_with("new file mode ") {
            status = "Added";
        } else if line.starts_with("deleted file mode ") {
            status = "Deleted";
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            status = "Binary";
            break;
        }
    }
    File {
        name: label(name),
        status,
        range,
        added,
        removed,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ink {
    Header,
    Hunk,
    Insert,
    Remove,
    Context,
}

#[derive(Default)]
struct Display {
    text: String,
    bands: Vec<(Ink, i32, i32)>,
    hunks: Vec<i32>,
    short: bool,
    controls: bool,
}

fn display(raw: &str) -> Display {
    let mut out = Display::default();
    let mut body = false;
    for (i, line) in raw.lines().enumerate() {
        if i >= VIEW_LINES || out.text.len() + line.len() > VIEW_BYTES {
            out.short = true;
            break;
        }
        let ink = if line.starts_with("@@") {
            body = true;
            out.hunks.push(i as i32);
            Ink::Hunk
        } else if !body || line.starts_with('\\') {
            Ink::Header
        } else if line.starts_with('+') {
            Ink::Insert
        } else if line.starts_with('-') {
            Ink::Remove
        } else {
            Ink::Context
        };
        if let Some((last, _, end)) = out.bands.last_mut()
            && *last == ink
        {
            *end += 1;
        } else {
            out.bands.push((ink, i as i32, i as i32 + 1));
        }
        let mut end = LINE_BYTES.min(line.len());
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        for c in line[..end].chars() {
            if unsafe_char(c) {
                out.controls = true;
                out.text.push('�');
            } else {
                out.text.push(c);
            }
        }
        if end < line.len() {
            out.short = true;
            out.text.push('…');
        }
        out.text.push('\n');
    }
    out
}

fn fill(view: &gtk::TextView, data: &Display, name: &str, headers: bool) {
    // Replace the buffer so tags and language styling can't leak across files.
    let b = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
    b.set_enable_undo(false);
    b.set_text(&data.text);
    let tag = |ink, bg, weight| {
        let t = gtk::TextTag::builder()
            .foreground(ink)
            .paragraph_background(bg)
            .weight(weight)
            .build();
        b.tag_table().add(&t);
        t
    };
    let add = tag("#b5fca9", "#123f27", 400);
    let remove = tag("#ffc2a3", "#462519", 400);
    syntax::apply(&b, name);
    let header = tag("#9abfa4", "#062517", 400);
    let hunk = tag("#9ee7db", "#0e3934", 700);
    for &(ink, first, end) in &data.bands {
        let style = match ink {
            Ink::Header => &header,
            Ink::Hunk => &hunk,
            Ink::Insert => &add,
            Ink::Remove => &remove,
            Ink::Context => continue,
        };
        if let (Some(a), Some(z)) = (b.iter_at_line(first), b.iter_at_line(end)) {
            b.apply_tag(style, &a, &z);
        }
    }
    // Long absolute names and Git object IDs can occupy a laptop's entire
    // viewport. Keep the metadata accessible without hiding actual edits.
    if let Some(first) = data.hunks.first()
        && let Some(stop) = b.iter_at_line(*first)
    {
        let metadata = gtk::TextTag::builder()
            .name("patch-headers")
            .invisible(!headers)
            .build();
        b.tag_table().add(&metadata);
        b.apply_tag(&metadata, &b.start_iter(), &stop);
    }
    b.place_cursor(&b.start_iter());
    view.set_buffer(Some(&b));
    if let Some(adj) = view.vadjustment() {
        adj.set_value(0.);
    }
    if let Some(adj) = view.hadjustment() {
        adj.set_value(0.);
    }
}

fn selector(files: &[File]) -> gtk::DropDown {
    let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
    let menu = gtk::DropDown::from_strings(&names);
    menu.set_expression(Some(gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<gtk::Expression>,
        "string",
    )));
    menu.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    menu.set_enable_search(files.len() > 6);
    menu.update_property(&[gtk::accessible::Property::Label("Changed file")]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(row) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let name = ui::short("");
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(38);
        row.set_child(Some(&name));
    });
    factory.connect_bind(|_, object| {
        let Some(row) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(name) = row.item().and_downcast::<gtk::StringObject>()
            && let Some(label) = row.child().and_downcast::<gtk::Label>()
        {
            label.set_text(&name.string());
            label.set_tooltip_text(Some(&name.string()));
        }
    });
    menu.set_factory(Some(&factory));
    menu
}

impl Review {
    pub fn parse(source: String) -> Result<Self, &'static str> {
        if source.len() > MAX_BYTES {
            return Err("This patch exceeds the 2 MiB review limit.");
        }
        if source.contains('\0') {
            return Err("Cannot review raw binary data.");
        }
        let files = sections(&source)?
            .windows(2)
            .map(|p| describe(&source, p[0]..p[1]))
            .collect();
        Ok(Self { source, files })
    }
    pub fn summary(&self) -> String {
        let n = self.files.len();
        let (plus, minus) = self
            .files
            .iter()
            .fold((0, 0), |(a, b), f| (a + f.added, b + f.removed));
        let noun = if n == 1 { "file" } else { "files" };
        format!("{n} {noun}  ·  +{plus}  −{minus}")
    }
    pub fn widget(self) -> gtk::Box {
        let panel = gtk::Box::new(V, 6);
        panel.add_css_class("patch");
        panel.set_vexpand(true);
        let menu = selector(&self.files);
        panel.append(&menu);

        let row = gtk::Box::new(H, 6);
        let status = ui::short("");
        status.add_css_class("minor");
        let plus = ui::label("", "patch-plus");
        let minus = ui::label("", "patch-minus");
        let position = ui::label("", "minor");
        let up = icons::button("go-up-symbolic");
        let down = icons::button("go-down-symbolic");
        up.set_tooltip_text(Some("Previous hunk"));
        down.set_tooltip_text(Some("Next hunk"));
        for l in [&status, &plus, &minus] {
            row.append(l);
        }
        row.append(&up);
        row.append(&position);
        row.append(&down);
        panel.append(&row);

        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(8)
            .right_margin(8)
            .top_margin(5)
            .bottom_margin(5)
            .pixels_above_lines(1)
            .pixels_below_lines(1)
            .build();
        view.update_property(&[gtk::accessible::Property::Label("Read-only file diff")]);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .build();
        panel.append(&scroll);
        let warning = ui::label("", "patch-warning");
        warning.set_wrap(true);
        warning.set_width_chars(1);
        panel.append(&warning);

        let foot = gtk::Box::new(H, 6);
        let wrap = gtk::CheckButton::with_label("Wrap");
        wrap.set_active(true);
        let editor = view.clone();
        wrap.connect_toggled(move |w| {
            editor.set_wrap_mode(if w.is_active() {
                gtk::WrapMode::WordChar
            } else {
                gtk::WrapMode::None
            })
        });
        foot.append(&wrap);
        let headers = gtk::CheckButton::with_label("Headers");
        headers.set_tooltip_text(Some("Show file headers and revision information"));
        headers.set_hexpand(true);
        headers.set_halign(gtk::Align::Start);
        let editor = view.clone();
        headers.connect_toggled(move |check| {
            if let Some(tag) = editor.buffer().tag_table().lookup("patch-headers") {
                tag.set_invisible(!check.is_active());
            }
        });
        foot.append(&headers);
        let doc = Rc::new(self);
        for (caption, all) in [("Copy diff", false), ("Copy all", true)] {
            let button = gtk::Button::with_label(caption);
            button.set_tooltip_text(Some(if all {
                "Copy the complete patch for all files"
            } else {
                "Copy this file's diff, including its headers"
            }));
            let source = doc.clone();
            let select = menu.clone();
            button.connect_clicked(move |b| {
                let raw = if all {
                    &source.source[..]
                } else {
                    let Some(f) = source.files.get(select.selected() as usize) else {
                        return;
                    };
                    &source.source[f.range.clone()]
                };
                b.clipboard().set_text(raw);
                b.set_label("Copied");
                let weak = b.downgrade();
                gtk::glib::timeout_add_local_once(
                    std::time::Duration::from_millis(1150),
                    move || {
                        if let Some(b) = weak.upgrade() {
                            b.set_label(caption);
                        }
                    },
                );
            });
            foot.append(&button);
        }
        panel.append(&foot);
        let hunks = Rc::new(RefCell::new(Vec::<i32>::new()));
        let current = Rc::new(Cell::new(0usize));
        for (button, back) in [(&up, true), (&down, false)] {
            let offsets = hunks.clone();
            let pos = current.clone();
            let label = position.clone();
            let view = view.clone();
            button.connect_clicked(move |_| {
                let offsets = offsets.borrow();
                let n = offsets.len();
                if n == 0 {
                    return;
                }
                let i = (pos.get() + if back { n - 1 } else { 1 }) % n;
                pos.set(i);
                label.set_text(&format!("{} / {n}", i + 1));
                let buffer = view.buffer();
                if let Some(iter) = buffer.iter_at_line(offsets[i]) {
                    buffer.place_cursor(&iter);
                    view.scroll_to_mark(&buffer.get_insert(), 0., true, 0., 0.08);
                }
            });
        }
        let select = move |menu: &gtk::DropDown| {
            let Some(file) = doc.files.get(menu.selected() as usize) else {
                return;
            };
            status.set_text(file.status);
            plus.set_text(&format!("+{}", file.added));
            minus.set_text(&format!("−{}", file.removed));
            let shown = display(&doc.source[file.range.clone()]);
            let n = shown.hunks.len();
            up.set_visible(n > 1);
            down.set_visible(n > 1);
            position.set_text(&match n {
                0 => String::new(),
                1 => "1 hunk".into(),
                _ => format!("1 / {n}"),
            });
            warning.set_visible(shown.short || shown.controls);
            warning.set_text(match (shown.short, shown.controls) {
                (true, true) => {
                    "Shortened preview with control characters hidden. Copy includes the original."
                }
                (true, false) => "Preview shortened. Copy includes the full diff.",
                _ => "Control characters replaced for display. Copy includes the original.",
            });
            headers.set_sensitive(shown.hunks.first().is_some_and(|&n| n > 0));
            fill(&view, &shown, &file.name, headers.is_active());
            hunks.replace(shown.hunks);
            current.set(0);
        };
        select(&menu);
        menu.connect_selected_notify(select);
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RUST: &str = "diff --git a/src/main.rs b/src/main.rs\nindex 0..1 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1,2 @@ fn main()\n-old\n+one\n+two\n@@ -34 +35 @@\n-猫\n+żółw\n\\ No newline at end of file\n";
    const NEW: &str = "diff --git a/new note.md b/new note.md\r\nnew file mode 100644\r\n--- /dev/null\r\n+++ b/new note.md\r\n@@ -0,0 +1 @@\r\n+hello";

    #[test]
    fn exact_slices_counts_and_hunk_targets() {
        let doc = Review::parse(format!("{RUST}{NEW}")).unwrap();
        assert_eq!(doc.summary(), "2 files  ·  +4  −2");
        let a = &doc.files[0];
        let b = &doc.files[1];
        assert_eq!(a.name, "src/main.rs");
        assert_eq!((a.added, a.removed), (3, 2));
        assert_eq!(b.name, "new note.md");
        assert_eq!(b.status, "Added");
        assert_eq!(&doc.source[a.range.clone()], RUST);
        assert_eq!(&doc.source[b.range.clone()], NEW);
        let shown = display(RUST);
        assert_eq!(shown.hunks, [4, 8]);
        assert!(shown.bands.contains(&(Ink::Insert, 6, 8)));
        assert!(shown.bands.contains(&(Ink::Header, 11, 12)));
        assert!(!display(NEW).controls);
    }

    #[test]
    fn unified_headers_inside_hunks_are_real_edits() {
        let raw = "--- a/a\n+++ b/a\n@@ -1 +1 @@\n--- x\n+++ y\n--- a/gone\t2026\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n";
        let doc = Review::parse(raw.into()).unwrap();
        assert_eq!(doc.files.len(), 2);
        assert_eq!((doc.files[0].added, doc.files[0].removed), (1, 1));
        assert_eq!(doc.files[1].name, "gone");
        assert_eq!(doc.files[1].status, "Deleted");
    }

    #[test]
    fn rename_only_and_binary_files_have_no_fake_line_counts() {
        let raw = "diff --git a/x b/y\nrename from x\nrename to b/y\ndiff --git a/mountain.png b/mountain.png\nBinary files a/mountain.png and b/mountain.png differ\n";
        let doc = Review::parse(raw.into()).unwrap();
        assert_eq!(doc.files[0].status, "Renamed");
        assert_eq!(doc.files[0].name, "b/y");
        assert_eq!(doc.files[1].status, "Binary");
        assert_eq!(doc.files[1].name, "mountain.png");
        assert_eq!(doc.summary(), "2 files  ·  +0  −0");
    }

    #[test]
    fn hostile_paths_and_controls_are_text_only() {
        let raw = "--- a/x\n+++ b/../../<b>\u{202e}name\n@@ -1 +1 @@\n-a\n+\u{1b}[41mb\n";
        let doc = Review::parse(raw.into()).unwrap();
        assert_eq!(doc.files[0].name, "../../<b>�name");
        assert!(display(raw).controls);
        assert!(!display(raw).text.contains('\u{1b}'));
        assert_eq!(doc.source, raw);
        assert!(Review::parse(format!("{RUST}\0")).is_err());
    }

    #[test]
    fn parser_and_layout_have_independent_limits() {
        assert!(Review::parse(String::new()).is_err());
        assert!(Review::parse("diff --git a/x b/x\n".repeat(MAX_FILES + 1)).is_err());
        assert!(Review::parse(format!("{RUST}{}", "a".repeat(MAX_BYTES))).is_err());
        assert!(Review::parse(format!("{RUST}{}", "\n".repeat(MAX_LINES))).is_err());
        let shown = display(&format!("@@ -0,0 +1 @@\n+{}", "猫".repeat(LINE_BYTES)));
        assert!(shown.short);
        assert!(shown.text.ends_with("…\n"));
        assert!(display(&"+x\n".repeat(VIEW_LINES + 1)).short);
    }
}
