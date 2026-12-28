//! Shared native markup for assistant replies and table cells.
use super::media;
use crate::{
    Event, emit,
    press::{self, Style},
    ui,
};
use gtk::{gdk, gio, glib, prelude::*};
use std::path::PathBuf;

fn escaped(s: &str) -> glib::GString {
    glib::markup_escape_text(&s.replace('\0', "�"))
}
const CODE: &str = r##"<span foreground="#b7fda2" background="#103c25">"##;

pub(super) fn ticks(s: &str) -> usize {
    s.bytes().take_while(|b| *b == b'`').count()
}

// Only a matching run of backticks protects pipes. A literal unmatched
// backtick must not swallow the rest of the line.
pub(super) fn code_end(s: &str, width: usize) -> Option<usize> {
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

const MAX_LINE: usize = 16 * 1024;

pub(crate) fn web_host(raw: &str) -> Option<String> {
    if raw.len() > 4096 || raw.chars().any(|c| c.is_control() || c.is_whitespace() ||
        matches!(c, '\\' | '<' | '>' | '"' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return None;
    }
    let (scheme, address) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = address.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains(['%', '@']) {
        return None;
    }
    let uri = glib::Uri::parse(raw, glib::UriFlags::ENCODED).ok()?;
    if uri.userinfo().is_some() {
        return None;
    }
    let host = uri.host().filter(|h| !h.is_empty())?;
    Some(glib::hostname_to_ascii(&host)?.to_string())
}

fn bare(s: &str) -> Option<&str> {
    let scheme = s.get(..7)?;
    if !scheme.eq_ignore_ascii_case("http://") && !s.get(..8)?.eq_ignore_ascii_case("https://") {
        return None;
    }
    let mut depth = 0;
    let mut square = 0;
    let mut end = s.len();
    for (pos, c) in s.char_indices() {
        if pos > 4096 {
            return None;
        }
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            '[' => square += 1,
            ']' if square > 0 => square -= 1,
            ')' | ']' | '}' | '<' | '>' | '"' | '`' | '“' | '”' | '‘' | '’' => {
                end = pos;
                break;
            }
            c if c.is_whitespace() => {
                end = pos;
                break;
            }
            _ => {}
        }
    }
    let href = s[..end].trim_end_matches(['.', ',', ':', ';', '!', '?', '\'', '*', '~']);
    web_host(href)?;
    Some(href)
}

fn anchor(address: &str, body: &str) -> String {
    let href = escaped(address);
    // GTK interprets the tooltip as markup after parsing the link.
    let title = escaped(&href);
    format!("<a href=\"{href}\" title=\"{title}\">{body}</a>")
}

// A review file reference is emitted after the finding's headline. Resolve
// the whole suffix, including paths with spaces, before looking for links.
pub(super) fn location<'a>(
    cwd: &std::path::Path,
    line: &'a str,
) -> Option<(&'a str, &'a str, PathBuf, u32)> {
    let (_, address) = line.rsplit_once(" — ")?;
    let (name, range) = address.rsplit_once(':')?;
    let (start, end) = range.split_once('-').unwrap_or((range, range));
    let first: u32 = start.parse().ok()?;
    let last: u32 = end.parse().ok()?;
    if first == 0 || last < first || !name.starts_with('/') {
        return None;
    }
    // Review output names literal source paths, not URL-encoded paths.
    let path = PathBuf::from(name);
    if name.len() > 4096
        || name.chars().any(char::is_control)
        || !path.starts_with(cwd)
        || path == cwd
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    let relative = path.strip_prefix(cwd).ok()?.to_str()?;
    let caption = address.get(name.len().checked_sub(relative.len())?..)?;
    Some((&line[..line.len() - address.len()], caption, path, first))
}

struct Inline<'a> {
    context: &'a media::Context,
    files: Vec<(String, PathBuf, Option<u32>)>,
}

impl<'a> Inline<'a> {
    fn new(context: &'a media::Context) -> Self {
        Self {
            context,
            files: Vec::new(),
        }
    }

    fn file(&mut self, path: PathBuf, line: Option<u32>) -> String {
        let mut uri = gio::File::for_path(&path).uri().to_string();
        if let Some(line) = line {
            uri.push_str(&format!("#L{line}"));
        }
        self.files.push((uri.clone(), path, line));
        uri
    }

    fn address(&mut self, raw: &str) -> Option<String> {
        if web_host(raw).is_some() {
            return Some(raw.into());
        }
        // A missing working directory keeps web and imported history from
        // ever reaching a local file, even through Markdown in a table.
        self.context.tx.as_ref()?;
        let path = media::local(self.context.cwd.as_deref()?, raw)?;
        Some(self.file(path, media::source_line(raw)))
    }

    fn markup(&mut self, text: &str, depth: u8, links: bool) -> String {
        if depth > 4 || text.len() > MAX_LINE {
            return escaped(text).into();
        }
        let mut s = text;
        let mut out = String::new();
        while let Some(pos) = s.find(['\\', '`', '*', '[', '~', '_', 'H', 'h', '<']) {
            out.push_str(&escaped(&s[..pos]));
            s = &s[pos..];
            let marker = s.as_bytes()[0];
            let before = text[..text.len() - s.len()].chars().next_back();
            if marker == b'\\' && s[1..].starts_with(['\\', '|', '`', '*', '[', ']', '~', '_']) {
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
                && let Some((caption, href, tail)) = media::link(s)
                && !caption.is_empty()
            {
                if let Some(url) = self.address(href) {
                    let caption = self.markup(caption, depth + 1, false);
                    out.push_str(&anchor(&url, &caption));
                } else {
                    out.push_str(&escaped(&s[..s.len() - tail.len()]));
                }
                s = tail;
                continue;
            }
            if links
                && marker == b'<'
                && let Some((href, tail)) = s[1..].split_once('>')
                && web_host(href).is_some()
            {
                out.push_str(&anchor(href, &escaped(href)));
                s = tail;
                continue;
            }
            if links
                && matches!(marker, b'H' | b'h')
                && before.is_none_or(|c| {
                    c.is_whitespace() || matches!(c, '(' | '[' | '\'' | '"' | '“' | '‘')
                })
                && let Some(href) = bare(s)
            {
                out.push_str(&anchor(href, &escaped(href)));
                s = &s[href.len()..];
                continue;
            }
            let style = if s.starts_with("**") {
                Some(("**", "b"))
            } else if s.starts_with("~~") {
                Some(("~~", "s"))
            } else if marker == b'*' {
                Some(("*", "i"))
            } else if marker == b'_' && !before.is_some_and(char::is_alphanumeric) {
                Some(if s.starts_with("__") {
                    ("__", "b")
                } else {
                    ("_", "i")
                })
            } else {
                None
            };
            if let Some((delimiter, tag)) = style
                && let Some((inner, tail)) = s[delimiter.len()..].split_once(delimiter)
                && !(marker == b'_' && tail.starts_with(char::is_alphanumeric))
                && !inner.is_empty()
                && inner.trim() == inner
            {
                let value = self.markup(inner, depth + 1, links);
                out.push_str(&format!("<{tag}>{value}</{tag}>"));
                s = tail;
                continue;
            }
            if marker == b'<' {
                out.push_str("&lt;");
            } else {
                out.push(char::from(marker));
            }
            s = &s[1..];
        }
        out.push_str(&escaped(s));
        out
    }

    fn prose(&mut self, text: &str) -> String {
        let mut body = String::new();
        for line in text.split_inclusive('\n') {
            let mut s = line.trim_end_matches(['\n', '\r']);
            let indent = s.len() - s.trim_start().len();
            body.push_str(&s[..indent]);
            s = &s[indent..];
            let header = s.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&header) && s[header..].starts_with(' ') {
                let size = match header {
                    1 => "122%",
                    2 => "112%",
                    _ => "102%",
                };
                let title = self.markup(s[header + 1..].trim_start(), 0, true);
                body.push_str(&format!(
                    r##"<span size="{size}" foreground="#b7fda2"><b>{title}</b></span>"##
                ));
            } else {
                let mut quote = false;
                if let Some(after) = s.strip_prefix("> ") {
                    body.push_str(r##"<span foreground="#abcbab">┃ "##);
                    quote = true;
                    s = after;
                }
                if let Some(after) = ["- ", "* ", "+ "].iter().find_map(|p| s.strip_prefix(p)) {
                    let bullet = if after.starts_with("[x] ") || after.starts_with("[X] ") {
                        s = &after[4..];
                        "[✓]"
                    } else if let Some(rest) = after.strip_prefix("[ ] ") {
                        s = rest;
                        "[ ]"
                    } else {
                        s = after;
                        "•"
                    };
                    body.push_str(&format!(
                        r##"<span foreground="#86ee76"><b>{bullet}</b></span> "##
                    ));
                }
                if self.context.tx.is_some()
                    && let Some(cwd) = self.context.cwd.as_deref()
                    && let Some((lead, display, path, first)) = location(cwd, s)
                {
                    body.push_str(&self.markup(lead, 0, true));
                    body.push_str(&anchor(&self.file(path, Some(first)), &escaped(display)));
                } else {
                    body.push_str(&self.markup(s, 0, true));
                }
                if quote {
                    body.push_str("</span>");
                }
            }
            if line.ends_with('\n') {
                body.push('\n');
            }
        }
        body
    }

    fn apply(self, label: &gtk::Label, markup: &str) {
        label.set_markup(markup);
        if !markup.contains("<a ") {
            return;
        }
        let tx = self.context.tx.clone();
        let files = self.files;
        label.connect_activate_link(move |label, uri| {
            if let Some((_, path, line)) = files.iter().find(|(target, _, _)| target == uri) {
                if let Some(tx) = &tx {
                    let evt = match line {
                        Some(n) => Event::PreviewLine(path.clone(), *n),
                        None => Event::Preview(path.clone()),
                    };
                    emit(tx, evt);
                }
            } else if let Some(host) = web_host(uri)
                && let Some(parent) = label.root().and_downcast::<gtk::Window>()
            {
                open_link(&parent, host, uri.to_owned());
            }
            glib::Propagation::Stop
        });
    }
}
pub(super) fn cell(ctx: &media::Context, label: &gtk::Label, text: &str) {
    let mut formatter = Inline::new(ctx);
    let rich = formatter.markup(text, 0, true);
    formatter.apply(label, &rich);
}
pub(super) fn paragraph(ctx: &media::Context, label: &gtk::Label, text: &str) {
    let mut formatter = Inline::new(ctx);
    let rich = formatter.prose(text);
    formatter.apply(label, &rich);
}

pub(crate) fn open_link(parent: &gtk::Window, host: String, uri: String) {
    use gtk::Orientation::{Horizontal as H, Vertical as V};
    let window = gtk::Window::builder()
        .transient_for(parent)
        .title("Open web link")
        .modal(true)
        .destroy_with_parent(true)
        .default_width(510)
        .build();
    let body = gtk::Box::new(V, 12);
    body.set_margin_start(21);
    body.set_margin_end(21);
    body.set_margin_top(16);
    body.set_margin_bottom(38);
    let secure = uri
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("https://"));
    let title = ui::label(
        if secure {
            "WEB LINK   /   HTTPS"
        } else {
            "WEB LINK   /   HTTP   ·   UNENCRYPTED"
        },
        if secure { "section" } else { "error" },
    );
    body.append(&title);
    let site = super::selectable("deck");
    site.set_text(&host);
    site.set_max_width_chars(46);
    body.append(&site);
    let link = super::selectable("web-address");
    link.set_text(&uri);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&link)
        .max_content_height(156)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    body.append(&scroll);
    let note = ui::label("This link will open in your default browser.", "web-notice");
    body.append(&note);
    let row = gtk::Box::new(H, 8);
    let key = |name, style| {
        let button = gtk::Button::new();
        press::key(&button, &ui::label(name, "action"), style);
        button
    };
    let copied = ui::label("COPY LINK", "action");
    let copy = gtk::Button::new();
    press::key(&copy, &copied, Style::Key);
    let value = uri.clone();
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&value);
        copied.set_text("COPIED");
    });
    row.append(&copy);
    let space = gtk::Box::new(H, 0);
    space.set_hexpand(true);
    row.append(&space);
    let cancel = key("CANCEL", Style::Key);
    let weak = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    row.append(&cancel);
    let open = key("OPEN BROWSER", Style::Primary);
    let weak = window.downgrade();
    open.connect_clicked(move |button| {
        let Some(window) = weak.upgrade() else { return };
        button.set_sensitive(false);
        let (win, btn, note) = (weak.clone(), button.downgrade(), note.clone());
        gtk::UriLauncher::new(&uri).launch(
            Some(&window),
            None::<&gio::Cancellable>,
            move |result| {
                if let Some(w) = win.upgrade() {
                    if result.is_ok() {
                        w.close();
                    } else {
                        note.set_text("Couldn’t open the browser. Try copying the link.");
                        note.add_css_class("error");
                        if let Some(b) = btn.upgrade() {
                            b.set_sensitive(true);
                        }
                    }
                }
            },
        );
    });
    row.append(&open);
    body.append(&row);
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    copy.grab_focus();
    window.present();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup_is_escaped_and_links_respect_the_media_boundary() {
        let context = media::Context::default();
        let mut rich = Inline::new(&context);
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
    fn markup_is_safe_and_preserves_code() {
        use crate::transcript::{Block, blocks};
        let raw = "**Summary**\n`a < b` & <b>literal</b>\n```rust\nlet x = 1;\n```";
        let parts: String = blocks(raw)
            .into_iter()
            .map(|block| match block {
                Block::Text(body) => Inline::new(&media::Context::default()).prose(body),
                Block::Code(_, source) => glib::markup_escape_text(source).to_string(),
                _ => unreachable!(),
            })
            .collect();
        let (_, plain, _) = gtk::pango::parse_markup(&parts, '\0').unwrap();
        assert_eq!(
            plain.as_str(),
            "Summary\na < b & <b>literal</b>\nlet x = 1;\n"
        );
    }

    #[test]
    fn headings_quotes_and_checklists_remain_selectable_text() {
        let ctx = media::Context::default();
        let html = Inline::new(&ctx).prose(
            "# Changes in `parse()`\n> Important **warning**\n- [x] _Checked_\n  + [ ] test_private_fn\n* ~~old~~ ✓");
        let (_, plain, _) = gtk::pango::parse_markup(&html, '\0').unwrap();
        assert_eq!(
            plain.as_str(),
            "Changes in parse()\n┃ Important warning\n[✓] Checked\n  [ ] test_private_fn\n• old ✓"
        );
        assert!(html.contains("<i>Checked</i>"));
        assert!(html.contains("<b>warning</b>"));
    }

    #[test]
    fn desktop_web_links_have_validated_destinations() {
        let ctx = media::Context::default();
        let mut fmt = Inline::new(&ctx);
        for bad in [
            "https://",
            "ftp://files.test",
            "file:///tmp/s",
            "https://u@x.test",
            "https://u:%ff@x.test",
            "https://user%40x.test",
            "https://x.test\\@y.test",
            "https://x.test/a b",
            "https://a.test/\u{202e}test",
            "https://x.test/\n",
            "//x.test",
        ] {
            assert_eq!(web_host(bad), None, "{bad}");
        }
        let markup = fmt.prose(
            "See https://x.test/a_(b)?n=2&v=1. (https://b.test/). <http://c.test> `https://d.test`",
        );
        assert_eq!(markup.matches("<a ").count(), 3);
        assert!(markup.contains("href=\"https://x.test/a_(b)?n=2&amp;v=1\""));
        assert!(markup.contains("href=\"https://b.test/\""));
        assert!(
            !fmt.prose("[https://a.test](javascript:bad)")
                .contains("<a ")
        );
        assert!(
            !fmt.prose("foohttps://b.test/ /http://b.test/")
                .contains("<a ")
        );
        assert!(
            fmt.prose("[Site](https://x.test/a(b)/?v=1&n=2)")
                .contains("href=\"https://x.test/a(b)/?v=1&amp;n=2\"")
        );
    }

    #[test]
    fn review_links_require_a_workspace_and_valid_line_range() {
        let dir = std::path::Path::new("/work/my tree");
        let text = "- [P1] Correct the bounds — /work/my tree/layout.rs:83-86";
        let (lead, caption, file, line) = location(dir, text).unwrap();
        assert_eq!(line, 83);
        assert_eq!(file, dir.join("layout.rs"));
        assert_eq!(
            format!("{lead}{caption}"),
            "- [P1] Correct the bounds — layout.rs:83-86"
        );
        for bad in [
            "no suffix",
            "/tmp/test:1-1",
            "/work/my tree/../x:1",
            "/work/my tree/x:3-1",
            "/work/my tree/x:0",
            "/work/my tree2/x:1",
        ] {
            assert!(location(dir, &format!("Test — {bad}")).is_none());
        }
        let ctx = media::Context::default();
        assert!(!Inline::new(&ctx).prose(text).contains("<a "));
    }

    #[test]
    fn oversized_lines_fall_back_to_literal_text() {
        let ctx = media::Context::default();
        let text = "[site](https://example.test/)".repeat(900);
        assert_eq!(Inline::new(&ctx).prose(&text), text);
    }
}
