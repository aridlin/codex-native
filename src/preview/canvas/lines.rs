//! Canvas line operations are a single buffer edit, even across many rows.
use super::{H, OPEN_LIMIT, Pane, V, click, gdk, glib, ui};
use gtk::prelude::*;
use std::rc::Rc;

#[derive(Clone, Copy)]
enum Edit {
    Indent,
    Outdent,
    Toggle(&'static str),
}

fn comment(name: &str) -> Option<&'static str> {
    Some(
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "py" | "sh" | "bash" | "zsh" | "fish" | "rb" | "toml" | "yaml" | "yml" | "ps1"
            | "r" | "pl" | "conf" => "#",
            "rs" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "js" | "mjs" | "cjs" | "ts"
            | "jsx" | "tsx" | "java" | "go" | "swift" | "kt" | "php" | "dart" | "scala"
            | "jsonc" => "//",
            "lua" | "sql" | "hs" => "--",
            _ => return None,
        },
    )
}

fn location(input: &str) -> Option<(i32, i32)> {
    let (line, col) = input.split_once(':').unwrap_or((input, "1"));
    let number = |s: &str| {
        let n = s.trim().parse::<i32>().ok()?;
        (n > 0).then(|| n - 1)
    };
    Some((number(line)?, number(col)?))
}

fn rows(mut text: &str) -> impl Iterator<Item = &str> {
    let empty = text.is_empty().then_some("");
    empty.into_iter().chain(std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let end = text.find(['\r', '\n', '\u{2029}']).map_or(text.len(), |i| {
            let tail = &text[i..];
            i + if tail.starts_with("\r\n") {
                2
            } else {
                tail.chars().next().unwrap().len_utf8()
            }
        });
        let (row, rest) = text.split_at(end);
        text = rest;
        Some(row)
    }))
}

/// Positions are character offsets, not bytes. Map both ends of a selection,
/// keeping its direction and its first column for a whole-line selection.
fn transform(text: &str, edit: Edit, points: [i32; 2]) -> (String, [i32; 2]) {
    let strip = match edit {
        Edit::Toggle(token) => {
            rows(text)
                .map(str::trim_start)
                .filter(|s| !s.is_empty())
                .all(|s| s.starts_with(token))
                && !text.trim().is_empty()
        }
        _ => false,
    };
    let prefix = match edit {
        Edit::Toggle(token) => format!("{token} "),
        _ => String::new(),
    };
    let mut result = String::with_capacity(text.len());
    let mut mapped = points;
    let mut base = 0;
    for line in rows(text) {
        let content = line.trim_start_matches([' ', '\t']);
        let indent = line.len() - content.len();
        let blank = content.trim().is_empty();
        let (at, removed, added) = match edit {
            Edit::Indent if !blank || points[0] == points[1] => (0, 0, "    "),
            Edit::Outdent if line.starts_with('\t') => (0, 1, ""),
            Edit::Outdent => (
                0,
                line.bytes().take(4).take_while(|c| *c == b' ').count(),
                "",
            ),
            Edit::Toggle(token) if strip && content.starts_with(token) => {
                let n = token.len() + usize::from(content[token.len()..].starts_with(' '));
                (indent, n, "")
            }
            Edit::Toggle(_) if !strip && (!blank || points[0] == points[1]) => {
                (indent, 0, prefix.as_str())
            }
            _ => (0, 0, ""),
        };
        result.push_str(&line[..at]);
        result.push_str(added);
        result.push_str(&line[at + removed..]);
        let offset = base + at as i32;
        for (i, p) in points.into_iter().enumerate() {
            if p >= offset && !(p == 0 && points[1 - i] > 0) {
                mapped[i] += added.len() as i32 - (p - offset).min(removed as i32);
            }
        }
        base += line.chars().count() as i32;
    }
    (result, mapped)
}

fn ready(s: &Pane) -> bool {
    s.editor.is_editable() && s.editor.is_mapped() && !s.saving.get() && !s.prompting.get()
}

fn apply(s: &Pane, edit: Edit) {
    if !ready(s) {
        return;
    }
    s.editor.grab_focus();
    let b = s.editor.buffer();
    let cursor = b.iter_at_offset(b.cursor_position());
    let anchor = b.iter_at_mark(&b.selection_bound());
    let (lo, hi) = b.selection_bounds().unwrap_or((cursor, cursor));
    let mut start = b.iter_at_line(lo.line()).unwrap();
    let mut end = if lo.offset() != hi.offset() && hi.starts_line() {
        hi
    } else {
        b.iter_at_line(hi.line() + 1)
            .unwrap_or_else(|| b.end_iter())
    };
    let base = start.offset();
    let size = end.offset() - base;
    if size as usize > OPEN_LIMIT {
        s.status("Select a smaller block of lines.");
        return;
    }
    let old = b.text(&start, &end, true);
    let (text, [head, tail]) =
        transform(&old, edit, [cursor.offset() - base, anchor.offset() - base]);
    if text == old.as_str() {
        return;
    }
    let increase = text.chars().count() as i32 - size;
    if increase > 0 && b.char_count().saturating_add(increase) > OPEN_LIMIT as i32 {
        s.status("Indentation or comments would exceed the Canvas size limit.");
        return;
    }
    b.begin_user_action();
    b.delete(&mut start, &mut end);
    b.insert(&mut start, &text);
    b.select_range(
        &b.iter_at_offset(base + head),
        &b.iter_at_offset(base + tail),
    );
    b.end_user_action();
    s.editor.scroll_mark_onscreen(&b.get_insert());
}

pub(super) fn position(s: &Pane) {
    let b = s.editor.buffer();
    let p = b.iter_at_offset(b.cursor_position());
    s.canvases
        .lines
        .set_label(&format!("{}:{}", p.line() + 1, p.line_offset() + 1));
}

fn jump(s: &Pane, field: &gtk::Entry, hint: &gtk::Label) {
    if !ready(s) {
        return;
    }
    let b = s.editor.buffer();
    let Some((line, col)) = location(&field.text()) else {
        hint.set_text("Use line or line:column");
        return;
    };
    let Some(mut end) = b.iter_at_line(line) else {
        hint.set_text(&format!("Choose line 1–{}", b.line_count()));
        return;
    };
    if !end.ends_line() {
        end.forward_to_line_end();
    }
    if col > end.line_offset() {
        hint.set_text(&format!("Choose column 1–{}", end.line_offset() + 1));
        return;
    }
    if let Some(at) = b.iter_at_line_offset(line, col) {
        s.canvases.lines.popdown();
        s.editor.grab_focus();
        b.place_cursor(&at);
        s.editor
            .scroll_to_mark(&b.get_insert(), 0.05, true, 0., 0.5);
    }
}

pub(super) fn connect(s: &Pane) {
    let menu = &s.canvases.lines;
    menu.set_direction(gtk::ArrowType::Up);
    menu.add_css_class("canvas-switcher");
    menu.set_tooltip_text(Some(
        "Line and column · Ctrl G\nIndent, outdent or toggle line comments",
    ));
    menu.update_property(&[gtk::accessible::Property::Label(
        "Canvas line and column, editing tools",
    )]);
    s.status_row.insert_child_after(menu, Some(&s.info));
    s.undo
        .bind_property("visible", menu, "visible")
        .sync_create()
        .build();
    let popup = gtk::Popover::new();
    popup.set_position(gtk::PositionType::Top);
    let list = gtk::Box::new(V, 5);
    list.add_css_class("canvas-list");
    let title = gtk::Box::new(H, 8);
    let label = ui::label("GO TO LINE", "section");
    label.set_hexpand(true);
    title.append(&label);
    title.append(&ui::label("Ctrl G", "minor"));
    list.append(&title);
    let row = gtk::Box::new(H, 5);
    row.add_css_class("file-find");
    let field = gtk::Entry::builder()
        .hexpand(true)
        .width_chars(10)
        .max_length(24)
        .placeholder_text("Line or line:column")
        .build();
    row.append(&field);
    let go = gtk::Button::with_label("Go");
    row.append(&go);
    list.append(&row);
    let hint = ui::label("", "minor");
    list.append(&hint);
    let field_ref = field.clone();
    let hint_ref = hint.clone();
    click(s, &go, move |s| jump(s, &field_ref, &hint_ref));
    let weak = Rc::downgrade(s);
    let hint_ref = hint.clone();
    field.connect_activate(move |field| {
        if let Some(s) = weak.upgrade() {
            jump(&s, field, &hint_ref)
        }
    });
    let button = |name: &str, keys: &str| {
        let b = gtk::Button::new();
        let body = gtk::Box::new(H, 8);
        let caption = ui::label(name, "");
        caption.set_hexpand(true);
        body.append(&caption);
        body.append(&ui::label(keys, "minor"));
        b.set_child(Some(&body));
        b.add_css_class("canvas-row");
        list.append(&b);
        b
    };
    let toggle = button("Toggle line comments", "Ctrl /");
    let indent = button("Indent lines", "Ctrl ]");
    let outdent = button("Outdent lines", "Ctrl [");
    let all = button("Select all", "Ctrl A");
    for (b, edit) in [(&indent, Edit::Indent), (&outdent, Edit::Outdent)] {
        click(s, b, move |s| {
            s.canvases.lines.popdown();
            apply(s, edit);
        });
    }
    click(s, &toggle, |s| {
        s.canvases.lines.popdown();
        if let Some(token) = comment(&s.name.text()) {
            apply(s, Edit::Toggle(token));
        }
    });
    click(s, &all, |s| {
        s.canvases.lines.popdown();
        if ready(s) {
            let b = s.editor.buffer();
            s.editor.grab_focus();
            b.select_range(&b.end_iter(), &b.start_iter());
        }
    });
    popup.set_child(Some(&list));
    let weak = Rc::downgrade(s);
    popup.connect_show(move |_| {
        let Some(s) = weak.upgrade() else { return };
        let count = s.editor.buffer().line_count();
        field.set_text(s.canvases.lines.label().as_deref().unwrap_or("1"));
        field.grab_focus();
        field.select_region(0, -1);
        hint.set_text(&format!("1–{count}   ·   Line or line:column"));
        let enabled = comment(&s.name.text()).is_some();
        toggle.set_sensitive(enabled);
        toggle.set_tooltip_text(
            (!enabled).then_some("No line comment syntax for this document type."),
        );
    });
    let weak = Rc::downgrade(s);
    let escape = gtk::EventControllerKey::new();
    escape.set_propagation_phase(gtk::PropagationPhase::Capture);
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(s) = weak.upgrade()
        {
            s.canvases.lines.popdown();
            s.editor.grab_focus();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    popup.add_controller(escape);
    menu.set_popover(Some(&popup));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, k, _, mods| {
        let pass = glib::Propagation::Proceed;
        let Some(s) = weak.upgrade() else { return pass };
        if !ready(&s)
            || !s.editor.has_focus()
            || mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK)
        {
            return pass;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        match (k, ctrl, shift) {
            (gdk::Key::g, true, false) => s.canvases.lines.popup(),
            (gdk::Key::slash, true, false) => {
                let Some(token) = comment(&s.name.text()) else {
                    return pass;
                };
                apply(&s, Edit::Toggle(token));
            }
            (gdk::Key::Tab, false, false) if s.editor.buffer().has_selection() => {
                apply(&s, Edit::Indent)
            }
            (gdk::Key::bracketright, true, false) => apply(&s, Edit::Indent),
            (gdk::Key::bracketleft, true, false)
            | (gdk::Key::Tab | gdk::Key::ISO_Left_Tab, false, true) => apply(&s, Edit::Outdent),
            _ => return pass,
        };
        glib::Propagation::Stop
    });
    s.editor.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_based_positions_require_positive_columns() {
        assert_eq!(location(" 12 : 5 "), Some((11, 4)));
        assert_eq!(location("1"), Some((0, 0)));
        for input in ["0", "-3", "2:0", "a", "2:", "1:3:2", "10000000000"] {
            assert_eq!(location(input), None);
        }
    }
    #[test]
    fn block_indent_preserves_line_endings_direction_and_unicode_offsets() {
        let src = "ł\r\n  x\n\n🙂";
        let (text, positions) = transform(src, Edit::Indent, [9, 0]);
        assert_eq!(text, "    ł\r\n      x\n\n    🙂");
        assert_eq!(positions, [21, 0]);
        assert_eq!(
            transform(&text, Edit::Outdent, positions),
            (src.into(), [9, 0])
        );
        assert_eq!(
            transform("\r\n", Edit::Indent, [0, 0]),
            ("    \r\n".into(), [4, 4])
        );
        assert_eq!(transform("", Edit::Indent, [0, 0]), ("    ".into(), [4, 4]));
    }
    #[test]
    fn outdent_removes_one_level_and_never_part_of_a_unicode_character() {
        assert_eq!(
            transform("\tę\n  a\n        b", Edit::Outdent, [1, 1]),
            ("ę\na\n    b".into(), [0, 0])
        );
    }
    #[test]
    fn comments_on_mixed_lines_round_trip_without_stripping_prior_comments() {
        let edit = Edit::Toggle("//");
        let (s, p) = transform("  // x\n\n\tę", edit, [0, 10]);
        assert_eq!(s, "  // // x\n\n\t// ę");
        assert_eq!(p, [0, 16]);
        assert_eq!(transform(&s, edit, p), ("  // x\n\n\tę".into(), [0, 10]));
        assert_eq!(
            transform("   ", Edit::Toggle("#"), [3, 3]),
            ("   # ".into(), [5, 5])
        );
    }
    #[test]
    fn comment_syntax_requires_a_known_filename_extension() {
        assert_eq!(comment("snippet.RS"), Some("//"));
        assert_eq!(comment("example.py"), Some("#"));
        assert_eq!(comment("db.sql"), Some("--"));
        for name in ["file.json", "Readme", "text.txt", "style.css"] {
            assert_eq!(comment(name), None);
        }
    }
}
