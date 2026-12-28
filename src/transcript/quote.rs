//! Quote displayed text without owning the system clipboard or submitting a
//! turn. One action group per transcript serves every native context menu.
use crate::{Client, Event, Sender, emit};
use gtk::{gdk, gio, glib, prelude::*};

pub(super) const LIMIT: usize = 64 * 1024;
thread_local! {
    static MENU: gio::Menu = {
        let menu = gio::Menu::new();
        menu.append(Some("Quote selection in reply"), Some("message.quote"));
        menu.freeze();
        menu
    };
}

pub fn label(label: &gtk::Label) {
    MENU.with(|m| label.set_extra_menu(Some(m)));
}
pub fn code(view: &gtk::TextView) {
    MENU.with(|m| view.set_extra_menu(Some(m)));
}

fn slice(text: &str, a: i32, b: i32) -> Option<String> {
    let first = usize::try_from(a.min(b)).ok()?;
    let count = a.abs_diff(b) as usize;
    (count != 0).then(|| {
        text.chars()
            .skip(first)
            .take(count.min(LIMIT + 1))
            .collect()
    })
}

// A menu can take keyboard focus. Walk up from the focus widget to its
// owner. Do not copy selections from another page, the composer or Preview.
fn selection(rows: &gtk::Box) -> Option<String> {
    let w = rows.root()?.focus()?;
    if !w.is_ancestor(rows) {
        return None;
    }
    for w in std::iter::successors(Some(w), |w| w.parent()) {
        if let Some(label) = w.downcast_ref::<gtk::Label>()
            && let Some((a, b)) = label.selection_bounds()
        {
            return slice(&label.text(), a, b);
        }
        if let Some(view) = w.downcast_ref::<gtk::TextView>()
            && !view.is_editable()
            && let Some((a, b)) = view.buffer().selection_bounds()
        {
            return Some(a.text(&b).to_string());
        }
    }
    None
}

pub fn mount(rows: &gtk::Box, tx: &Sender) {
    let actions = gio::SimpleActionGroup::new();
    let action = gio::SimpleAction::new("quote", None);
    let weak = rows.downgrade();
    let tx = tx.clone();
    action.connect_activate(move |_, _| {
        if let Some(rows) = weak.upgrade() {
            emit(&tx, Event::Quote(selection(&rows).unwrap_or_default()));
        }
    });
    actions.add_action(&action);
    rows.insert_action_group("message", Some(&actions));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, mods| {
        if k == gdk::Key::r
            && mods.contains(gdk::ModifierType::CONTROL_MASK)
            && !mods.intersects(
                gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            )
        {
            action.activate(None);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    rows.add_controller(keys);
}

fn format_quote(raw: &str, has_draft: bool) -> Result<String, &'static str> {
    if raw.len() > LIMIT {
        return Err("Select a shorter passage to quote (up to 64 KiB).");
    }
    if raw.trim().is_empty() {
        return Err("Select some message text or code to quote.");
    }
    let mut out = String::new();
    if has_draft {
        out.push_str("\n\n");
    }
    for line in raw.replace("\r\n", "\n").replace('\r', "\n").lines() {
        out.push_str("> ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    Ok(out)
}

impl Client {
    pub fn quote(&self, raw: &str) {
        let prompt = &self.ui.prompt;
        if !prompt.is_editable() || !prompt.is_mapped() {
            self.ui
                .message("Wait until the message field is available.", false);
            return;
        }
        let buffer = prompt.buffer();
        let text = match format_quote(raw, buffer.char_count() != 0) {
            Ok(text) => text,
            Err(error) => return self.ui.message(error, false),
        };
        // Always append, even if an earlier draft selection is still active.
        // Quoting preserves file mention positions and undo history.
        buffer.begin_user_action();
        buffer.end_user_action();
        buffer.begin_user_action();
        let mut end = buffer.end_iter();
        buffer.insert(&mut end, &text);
        buffer.place_cursor(&end);
        buffer.end_user_action();
        prompt.grab_focus();
        // The composer may grow several lines on the next allocation. An
        // immediate scroll would still be targeting a single-line viewport.
        let first = std::cell::Cell::new(true);
        prompt.add_tick_callback(move |view, _| {
            if first.replace(false) {
                return glib::ControlFlow::Continue;
            }
            let b = view.buffer();
            if b.cursor_position() == b.char_count()
                && view.has_focus()
                && let Some(adj) = view.vadjustment()
            {
                let (top, h) = view.line_yrange(&b.end_iter());
                let y = top + h + view.top_margin() + view.bottom_margin();
                adj.set_value((f64::from(y) - adj.page_size()).max(adj.lower()));
            }
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_selection_offsets_and_reverse_drag() {
        assert_eq!(slice("Żółw 🐢", 6, 2).as_deref(), Some("łw 🐢"));
        assert_eq!(slice("text", 0, 0), None);
    }
    #[test]
    fn quote_prefixes_each_line_and_keeps_code_indent() {
        assert_eq!(
            format_quote("/plan\r\n\r\n    let n=1;\r/new\n", false).unwrap(),
            "> /plan\n> \n>     let n=1;\n> /new\n\n"
        );
        assert_eq!(format_quote("source", true).unwrap(), "\n\n> source\n\n");
        assert!(format_quote(" \t", false).is_err());
        assert!(format_quote(&"é".repeat(LIMIT), false).is_err());
    }
}
