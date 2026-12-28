//! Keep wrapping and folding separate from the source. Find and quoting
//! use the original buffer, Copy and Canvas also retain the final newline.
use super::{Sender, canvas_button, quote};
use gtk::{glib, prelude::*};

fn summary(language: &str, text: &str) -> (String, bool) {
    let lines = text.lines().count();
    let name = if language.is_empty() {
        "CODE".into()
    } else {
        language.to_uppercase()
    };
    let unit = if lines == 1 { "line" } else { "lines" };
    // At 16 lines the regular code area already uses its full height.
    (format!("{name}  ·  {lines} {unit}"), lines < 16)
}

fn disclosure(scroll: &gtk::ScrolledWindow, text: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("code-action");
    button.add_css_class("code-fold");
    button.set_hexpand(true);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let down = crate::icons::icon("go-down-symbolic");
    let right = crate::icons::icon("go-next-symbolic");
    let title = gtk::Label::new(Some(text));
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.);
    title.set_hexpand(true);
    title.add_css_class("code-language");
    row.append(&down);
    row.append(&right);
    row.append(&title);
    button.set_child(Some(&row));
    let weak = button.downgrade();
    let refresh = move |s: &gtk::ScrolledWindow| {
        let Some(b) = weak.upgrade() else { return };
        let expanded = s.get_visible();
        down.set_visible(expanded);
        right.set_visible(!expanded);
        b.set_tooltip_text(Some(if expanded {
            "Collapse code"
        } else {
            "Expand code"
        }));
        b.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
    };
    refresh(scroll);
    scroll.connect_visible_notify(refresh);
    let scroll = scroll.clone();
    button.connect_clicked(move |_| {
        scroll.remove_css_class("find-opened");
        scroll.set_visible(!scroll.get_visible());
    });
    button
}

// A collapsed block remains searchable. Only undo a temporary expansion
// while the user has left the disclosure alone.
pub(crate) fn reveal(view: &gtk::TextView) -> Option<gtk::ScrolledWindow> {
    let scroll = view.parent().and_downcast::<gtk::ScrolledWindow>()?;
    if !view.has_css_class("code-body") || scroll.get_visible() {
        return None;
    }
    scroll.add_css_class("find-opened");
    scroll.set_visible(true);
    Some(scroll)
}

pub(crate) fn restore(scroll: &gtk::ScrolledWindow) {
    if scroll.has_css_class("find-opened") {
        scroll.remove_css_class("find-opened");
        scroll.set_visible(false);
    }
}

pub(super) fn append(rows: &gtk::Box, language: &str, text: &str, tx: Option<&Sender>) {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("code-block");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    header.add_css_class("code-toolbar");
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .accepts_tab(false)
        .wrap_mode(gtk::WrapMode::None)
        .left_margin(12)
        .right_margin(12)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    view.add_css_class("code-body");
    if tx.is_some() {
        quote::code(&view);
    }
    view.buffer()
        .set_text(text.strip_suffix('\n').unwrap_or(text));
    crate::syntax::apply(&view.buffer(), language);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&view)
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .build();
    crate::text_size::code_view(&scroll, text);
    let (caption, can_grow) = summary(language, text);
    header.append(&disclosure(&scroll, &caption));
    let wrap = gtk::ToggleButton::with_label("Wrap");
    wrap.add_css_class("code-action");
    wrap.add_css_class("code-wrap");
    wrap.set_tooltip_text(Some("Wrap long lines in this code block"));
    let area = scroll.clone();
    wrap.connect_toggled(move |b| {
        let wrapped = b.is_active();
        area.remove_css_class("find-opened");
        area.set_visible(true);
        view.set_wrap_mode(if wrapped {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        // A one-line command might occupy several display lines. Let short
        // samples grow on wrap, keeping a ceiling above the largest text zoom.
        if can_grow {
            const MAX_HEIGHT: i32 = 16 * 32 + 24;
            area.set_max_content_height(if wrapped { MAX_HEIGHT } else { -1 });
            area.set_propagate_natural_height(wrapped);
        }
    });
    header.append(&wrap);
    let copy = gtk::Button::with_label("Copy");
    copy.add_css_class("code-action");
    let raw = text.to_owned();
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&raw);
        b.set_label("Copied");
        let weak = b.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1300), move || {
            if let Some(button) = weak.upgrade() {
                button.set_label("Copy");
            }
        });
    });
    header.append(&copy);
    if let Some(tx) = tx {
        header.append(&canvas_button(tx, language, text));
    }
    frame.append(&header);
    frame.append(&scroll);
    rows.append(&frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caption_counts_source_lines_even_when_wrapped() {
        assert_eq!(summary("rust", &"x".repeat(900)).0, "RUST  ·  1 line");
        assert_eq!(summary("", "").0, "CODE  ·  0 lines");
        assert_eq!(summary("c++", "a\r\n\r\nb\r\n").0, "C++  ·  3 lines");
    }

    #[test]
    fn only_short_blocks_can_grow_to_fit_wrapped_lines() {
        assert!(summary("", &"x\n".repeat(15)).1);
        assert!(!summary("", &"x\n".repeat(16)).1);
    }
}
