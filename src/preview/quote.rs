//! Append only a deliberate selection to the composer currently on screen.
//! No auto-attachment, clipboard round trip or link to a file on disk.
use super::{Pane, State, gdk, gio, glib};
use crate::transcript::quote;
use gtk::prelude::*;
use std::rc::Rc;

const HINT: &str =
    "Add selection to draft · Ctrl R  ·  Select all first with Ctrl A for the whole document";
const EMPTY: &str = "Select text first · Ctrl A for all";
const LONG: &str = "Select a shorter passage · 64 KiB limit";

fn location(start: i32, end: i32, at_line_start: bool) -> String {
    // The exclusive end of a selection by line can be the first character
    // of the next line. Do not claim it in the source reference.
    let first = start + 1;
    let last = (end + 1 - i32::from(at_line_start)).max(first);
    if first == last {
        format!("line {first}")
    } else {
        format!("lines {first}–{last}")
    }
}

fn passage(name: &str, canvas: bool, at: &str, body: &str) -> Result<String, &'static str> {
    if body.trim().is_empty() {
        return Err(EMPTY);
    }
    let file = name.rsplit('/').next().unwrap_or_default();
    let name = file
        .chars()
        .take(240)
        .map(|c| {
            if c.is_control() || matches!(c,'\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect::<String>();
    let kind = if canvas { "Canvas" } else { "Preview" };
    let language = match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("rs") => " · Rust",
        Some("py") => " · Python",
        Some("js" | "jsx" | "mjs") => " · JavaScript",
        Some("ts" | "tsx") => " · TypeScript",
        Some("md" | "markdown") => " · Markdown",
        Some("cpp" | "cc" | "hpp") => " · C++",
        Some("cs") => " · C#",
        Some("sh" | "bash") => " · Shell",
        _ => "",
    };
    let mut out = format!("{kind} · {name}{language} · {at}\n");
    if out.len() + body.len() > quote::LIMIT {
        return Err(LONG);
    }
    out.push_str(body);
    Ok(out)
}

impl State {
    fn add_selection(&self) -> Result<(), &'static str> {
        if self.saving.get() || self.prompting.get() || !self.copy.is_mapped() {
            return Ok(());
        }
        let (at, body) = if let Some(view) = self.sheet.active() {
            view.passage()
        } else if self.markdown.active() {
            (
                "Rendered text".to_owned(),
                quote::selection(&self.markdown.view).ok_or(EMPTY)?,
            )
        } else {
            let buffer = self.editor.buffer();
            let (a, b) = buffer.selection_bounds().ok_or(EMPTY)?;
            if b.offset() - a.offset() > quote::LIMIT as i32 {
                return Err(LONG);
            }
            (
                location(a.line(), b.line(), b.starts_line()),
                a.text(&b).to_string(),
            )
        };
        let at = match self.sheet.number.get() {
            Some(number) => format!("sheet {number} · {at}"),
            None => at,
        };
        let raw = passage(&self.name.text(), self.editor.is_editable(), &at, &body)?;
        let prompt = self
            .prompt
            .upgrade()
            .filter(|p| p.is_editable())
            .ok_or("Wait for the message field")?;
        // A narrow Preview hides the entire chat. Return to it before the
        // shared quote action checks visibility and restores the caret.
        if !prompt.is_mapped()
            && self
                .root
                .parent()
                .and_downcast::<gtk::Paned>()
                .and_then(|p| p.start_child())
                .is_some_and(|chat| !chat.is_visible())
        {
            self.hide();
        }
        quote::append(&prompt, &raw)?;
        self.status("Added to draft");
        Ok(())
    }
}

pub(super) fn connect(s: &Pane, button: &gtk::Button) {
    button.set_tooltip_text(Some(HINT));
    button.set_focus_on_click(false);
    button.update_property(&[gtk::accessible::Property::Label("Add selection to draft")]);
    s.copy
        .bind_property("visible", button, "visible")
        .sync_create()
        .build();
    let weak = Rc::downgrade(s);
    let add = gio::SimpleAction::new("quote", None);
    add.connect_activate(move |_, _| {
        if let Some(s) = weak.upgrade()
            && let Err(e) = s.add_selection()
        {
            s.status(e);
        }
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&add);
    s.root.insert_action_group("preview", Some(&group));
    button.set_action_name(Some("preview.quote"));
    let menu = gio::Menu::new();
    menu.append(Some("Add selection to draft"), Some("preview.quote"));
    s.editor.set_extra_menu(Some(&menu));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, key, _, mods| {
        if key == gdk::Key::r
            && mods.contains(gdk::ModifierType::CONTROL_MASK)
            && !mods.intersects(
                gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            )
            && let Some(s) = weak.upgrade()
            && s.copy.is_mapped()
            && s.search.bar.focus_child().is_none()
        {
            add.activate(None);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    s.root.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_end_excludes_unselected_next_line() {
        assert_eq!(location(1, 2, true), "line 2");
        assert_eq!(location(1, 2, false), "lines 2–3");
        assert_eq!(location(2, 7, true), "lines 3–7");
    }
    #[test]
    fn document_passages_keep_whitespace_without_directory_names() {
        assert_eq!(
            passage("/work/Łódź.rs", true, "line 4", "    let n=1;\n").unwrap(),
            "Canvas · Łódź.rs · Rust · line 4\n    let n=1;\n"
        );
        assert_eq!(
            passage("a\n/new.rs", false, "line 1", "abc").unwrap(),
            "Preview · new.rs · Rust · line 1\nabc"
        );
        assert_eq!(
            passage("a\nb.txt", false, "A1:B3", "a\tb").unwrap(),
            "Preview · a�b.txt · A1:B3\na\tb"
        );
        assert!(passage("x", false, "line 2", " \n\t").is_err());
        assert!(passage("x", false, "line 2", &"è".repeat(quote::LIMIT / 2)).is_err());
    }
}
