//! A read-only index of user bubbles in the current transcript. Take a snapshot
//! on demand, so paging and streaming don't require a second history model.
use crate::{
    icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Default, Clone)]
pub(super) struct Navigator {
    window: Rc<glib::WeakRef<gtk::Window>>,
    marked: Rc<glib::WeakRef<gtk::Widget>>,
    generation: Rc<Cell<u64>>,
}

impl Navigator {
    pub(super) fn new(rows: &gtk::Box) -> Self {
        let nav = Self::default();
        let hidden = nav.clone();
        rows.connect_unmap(move |_| hidden.close());
        nav
    }

    pub(super) fn close(&self) {
        if let Some(window) = self.window.upgrade() {
            window.close();
        }
        self.clear();
    }

    fn clear(&self) {
        if let Some(row) = self.marked.upgrade() {
            row.remove_css_class("jump-target");
            row.queue_draw();
        }
        self.marked.set(None);
    }

    pub(super) fn mark(&self, row: &gtk::Widget) {
        self.clear();
        self.marked.set(Some(row));
        row.add_css_class("jump-target");
        row.queue_draw();
        let nav = self.clone();
        let serial = self.generation.get().wrapping_add(1);
        self.generation.set(serial);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if nav.generation.get() == serial {
                nav.clear();
            }
        });
    }
}

struct Prompt {
    number: usize,
    row: glib::WeakRef<gtk::Widget>,
    text: glib::GString,
}

fn collect(w: &gtk::Widget, text: &mut String) {
    if let Some(label) = w.downcast_ref::<gtk::Label>() {
        if w.has_css_class("user-body") || w.has_css_class("user-files") {
            text.push_str(&label.text());
            text.push(' ');
        }
        return;
    }
    let mut child = w.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        collect(&widget, text);
    }
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn snapshot(rows: &gtk::Box) -> Vec<Prompt> {
    let mut child = rows.first_child();
    let mut prompts = Vec::new();
    while let Some(row) = child {
        child = row.next_sibling();
        if row.has_css_class("user-row")
            && let Some(paper) = row
                .last_child()
                .and_downcast::<gtk::Overlay>()
                .and_then(|o| o.child())
        {
            let mut text = String::new();
            collect(&row, &mut text);
            prompts.push(Prompt {
                number: prompts.len() + 1,
                row: paper.downgrade(),
                text: normalize(&text).into(),
            });
        }
    }
    prompts
}

struct Hit {
    row: glib::WeakRef<gtk::Widget>,
    number: usize,
    markup: String,
}

fn pattern(query: &str) -> Option<glib::Regex> {
    glib::Regex::new(
        &glib::Regex::escape_string(query),
        glib::RegexCompileFlags::CASELESS,
        glib::RegexMatchFlags::empty(),
    )
    .ok()
    .flatten()
}

fn preview(text: &glib::GStr, regex: Option<&glib::Regex>) -> Option<String> {
    let (begin, end) = if let Some(regex) = regex {
        let found = regex.match_(text, glib::RegexMatchFlags::empty()).ok()?;
        if !found.matches() {
            return None;
        }
        let (start, end) = found.fetch_pos(0)?;
        (start as usize, end as usize)
    } else {
        (0, 0)
    };
    let s = text.as_str();
    // Bound the text sent to Pango. Keep the match visible even when the
    // prompt starts with a very long paste or a list of attachments.
    let start = if s[..end].chars().take(43).count() > 42 {
        s[..begin]
            .char_indices()
            .rev()
            .nth(15)
            .map_or(0, |(i, _)| i)
    } else {
        0
    };
    let stop = s[begin..]
        .char_indices()
        .nth(120)
        .map_or(s.len(), |(i, _)| begin + i);
    let end = end.min(stop);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&glib::markup_escape_text(&s[start..begin]));
    if end > begin {
        out.push_str("<b><u>");
        out.push_str(&glib::markup_escape_text(&s[begin..end]));
        out.push_str("</u></b>");
    }
    out.push_str(&glib::markup_escape_text(&s[end..stop]));
    if stop < s.len() {
        out.push('…');
    }
    Some(out)
}

fn results(store: &gio::ListStore) -> (gtk::ListView, gtk::SingleSelection) {
    let selection = gtk::SingleSelection::new(Some(store.clone()));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(|_, obj| {
        let Some(item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(value) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let hit = value.borrow::<Hit>();
        let row = gtk::Box::new(H, 12);
        let number = ui::label(&format!("{:02}", hit.number), "prompt-number");
        number.set_width_chars(3);
        row.append(&number);
        let text = ui::short("");
        text.set_markup(&hit.markup);
        row.append(&text);
        item.set_child(Some(&row));
    });
    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    list.add_css_class("prompt-index");
    list.set_single_click_activate(true);
    (list, selection)
}

impl crate::Client {
    pub fn open_jump(&self) {
        if !self.foreground || !self.ui.history.is_mapped() {
            return;
        }
        let nav = self.active.log.navigator.clone();
        if let Some(window) = nav.window.upgrade() {
            window.present();
            return;
        }
        let prompts = snapshot(&self.ui.transcript);
        let dialog = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .destroy_with_parent(true)
            .modal(true)
            .title("Jump to message")
            .default_width(620)
            .default_height(440)
            .build();
        nav.window.set(Some(&dialog));
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(20);
        body.set_margin_end(24);
        body.set_margin_top(14);
        body.set_margin_bottom(20);
        let head = gtk::Box::new(H, 14);
        head.append(&ui::label("JUMP  /  YOUR MESSAGES", "section"));
        let title = ui::short(&self.ui.title.text());
        title.add_css_class("minor");
        head.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close (Esc)"));
        head.append(&close);
        body.append(&head);
        let search = gtk::Entry::builder()
            .placeholder_text("Search messages and file names")
            .build();
        search.add_css_class("jump-search");
        body.append(&press::plate(&search, &search, Style::Field));
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let (list, selection) = results(&store);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let empty = ui::label(
            if prompts.is_empty() {
                "No messages from you loaded yet"
            } else {
                "No matches in loaded messages"
            },
            "minor",
        );
        empty.set_halign(gtk::Align::Center);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroller));
        overlay.add_overlay(&empty);
        body.append(&overlay);
        let footer = gtk::Box::new(H, 10);
        let count = ui::short("");
        count.add_css_class("minor");
        count.add_css_class("jump-count");
        footer.append(&count);
        let latest = gtk::Button::new();
        press::key(&latest, &ui::label("LATEST  ↓", "action"), Style::Key);
        footer.append(&latest);
        let go = gtk::Button::new();
        press::key(&go, &ui::label("JUMP  ↵", "action"), Style::Primary);
        footer.append(&go);
        body.append(&footer);
        dialog.set_child(Some(&press::plate(&body, &body, Style::Paper)));

        let weak = dialog.downgrade();
        let history = self.ui.history.downgrade();
        let follow = self.ui.follow.clone();
        let jump = Rc::new(move |item: Option<glib::Object>| {
            let Some(history) = history.upgrade() else {
                return;
            };
            if let Some(item) = item {
                let Some(hit) = item.downcast_ref::<glib::BoxedAnyObject>() else {
                    return;
                };
                let Some(row) = hit.borrow::<Hit>().row.upgrade() else {
                    return;
                };
                follow.jump(&history, &row);
                nav.mark(&row);
            } else {
                nav.clear();
                follow.bottom(&history);
            }
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
        let activate = jump.clone();
        list.connect_activate(move |list, position| {
            if let Some(item) = list.model().and_then(|model| model.item(position)) {
                activate(Some(item));
            }
        });
        let selected = selection.clone();
        let activate = jump.clone();
        go.connect_clicked(move |_| {
            if let Some(item) = selected.selected_item() {
                activate(Some(item));
            }
        });
        latest.connect_clicked(move |_| jump(None));
        let enter = go.clone();
        search.connect_activate(move |_| enter.emit_clicked());
        let weak = dialog.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
        let view = list.clone();
        let selected = selection.clone();
        let filter = move |entry: &gtk::Entry| {
            let query = normalize(&entry.text());
            let regex = (!query.is_empty()).then(|| pattern(&query)).flatten();
            let hits = prompts
                .iter()
                .rev()
                .filter_map(|p| {
                    if !query.is_empty() && regex.is_none() {
                        return None;
                    }
                    let markup = preview(p.text.as_gstr(), regex.as_ref())?;
                    Some(glib::BoxedAnyObject::new(Hit {
                        number: p.number,
                        row: p.row.clone(),
                        markup,
                    }))
                })
                .collect::<Vec<_>>();
            store.splice(0, store.n_items(), &hits);
            empty.set_visible(hits.is_empty());
            go.set_sensitive(!hits.is_empty());
            count.set_text(&format!(
                "{} / {} loaded   ·   ↑ ↓ Select",
                hits.len(),
                prompts.len()
            ));
            if !hits.is_empty() {
                selected.set_selected(0);
                if view.is_mapped() {
                    view.scroll_to(0, gtk::ListScrollFlags::empty(), None);
                }
            }
        };
        filter(&search);
        search.connect_changed(filter);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gdk::Key::Escape => {
                    if let Some(window) = weak.upgrade() {
                        window.close();
                    }
                    return glib::Propagation::Stop;
                }
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                gdk::Key::Page_Up => -7,
                gdk::Key::Page_Down => 7,
                _ => return glib::Propagation::Proceed,
            };
            if selection.n_items() > 0 {
                let position = selection
                    .selected()
                    .saturating_add_signed(step)
                    .min(selection.n_items() - 1);
                selection.set_selected(position);
                list.scroll_to(position, gtk::ListScrollFlags::empty(), None);
            }
            glib::Propagation::Stop
        });
        dialog.add_controller(keys);
        dialog.present();
        search.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_literal_unicode_and_escape_markup() {
        let line = glib::GString::from("ŁÓDŹ [a.*] <&>");
        let query = pattern("łódź [a.*]");
        assert_eq!(
            preview(line.as_gstr(), query.as_ref()).unwrap(),
            "<b><u>ŁÓDŹ [a.*]</u></b> &lt;&amp;&gt;"
        );
        assert!(preview(line.as_gstr(), pattern("[a]").as_ref()).is_none());
    }
    #[test]
    fn long_prompts_keep_match_in_context() {
        let line = glib::GString::from(format!("{} needle {}", "🐧".repeat(900), "ą".repeat(500)));
        let snippet = preview(line.as_gstr(), pattern("Needle").as_ref()).unwrap();
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        assert!(snippet.contains("<b><u>needle</u></b>"));
        assert!(snippet.chars().count() < 160);
        assert_eq!(normalize("   file.pdf\n    a\tb   "), "file.pdf a b");
    }
}
