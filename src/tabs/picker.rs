//! An overview of the tab row, detached editors and recently closed tabs.
//! Selecting a result routes to its original page key, even after reordering.
use super::{Action, Item};
use crate::{
    Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Main(usize),
    Window,
    Closed,
}
impl Place {
    fn label(self) -> String {
        match self {
            Self::Main(n) => format!("{n:02}"),
            Self::Window => "WINDOW".into(),
            Self::Closed => "CLOSED".into(),
        }
    }
}

fn matches(words: &str, text: &str) -> bool {
    words.split_whitespace().all(|w| text.contains(w))
}

pub(crate) fn show(
    parent: &gtk::ApplicationWindow,
    tx: &Sender,
    current: u64,
    items: Vec<(Place, Item)>,
) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title("Search tabs")
        .default_width(588)
        .default_height(408)
        .build();
    win.add_css_class("chat-management-dialog");
    win.add_css_class("bookmark-list");
    let body = gtk::Box::new(V, 9);
    body.set_margin_start(17);
    body.set_margin_end(17);
    body.set_margin_top(12);
    body.set_margin_bottom(38);
    let head = gtk::Box::new(H, 8);
    let count = items.iter().filter(|(p, _)| *p != Place::Closed).count();
    let title = ui::label(
        &format!(
            "TABS    /    {count} OPEN    ·    {} RECENTLY CLOSED",
            items.len() - count
        ),
        "section",
    );
    title.set_hexpand(true);
    head.append(&title);
    let close = icons::button("window-close-symbolic");
    let weak = win.downgrade();
    close.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    head.append(&close);
    body.append(&head);
    let query = gtk::Entry::builder()
        .placeholder_text("Find a tab by title, mode or status")
        .build();
    body.append(&press::plate(&query, &query, Style::Field));
    let list = gtk::ListBox::new();
    list.add_css_class("action-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(true);
    let empty = ui::label("No matching tabs.", "minor");
    list.set_placeholder(Some(&empty));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .margin_start(8)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(12)
        .build();
    let plate = press::plate(&scroll, &list, Style::Panel);
    plate.set_vexpand(true);
    body.append(&plate);
    let mut keys = Vec::new();
    let mut words = Vec::new();
    for (place, tab) in items {
        let row = gtk::ListBoxRow::new();
        let line = gtk::Box::new(H, 9);
        line.set_margin_top(7);
        line.set_margin_bottom(7);
        line.set_margin_start(9);
        line.set_margin_end(8);
        let location = place.label();
        let number = ui::label(&location, "minor");
        number.set_width_chars(6);
        line.append(&number);
        line.append(&ui::product_icon(tab.web));
        let label = ui::short(&tab.title);
        label.set_hexpand(true);
        label.set_tooltip_text(Some(&tab.title));
        if tab.unread {
            label.add_css_class("unread-task");
        }
        line.append(&label);
        if tab.key == current && place != Place::Closed {
            line.append(&ui::label("HERE", "minor"));
        }
        if !tab.status.is_empty() {
            line.append(&ui::label(tab.status, "section"));
        }
        if place == Place::Closed {
            line.append(&ui::label("Reopen", "minor"));
        }
        row.set_child(Some(&line));
        list.append(&row);
        let product = if tab.web { "chatgpt" } else { "codex" };
        words.push(
            format!(
                "{location} {product} {} {} {}",
                tab.title,
                tab.status,
                if place == Place::Closed {
                    "reopen"
                } else {
                    "open"
                }
            )
            .to_lowercase(),
        );
        keys.push((place, tab.key));
    }
    let source = tx.clone();
    let weak = win.downgrade();
    list.connect_row_activated(move |_, row| {
        if let Some((place, key)) = keys.get(row.index() as usize)
            && let Some(w) = weak.upgrade()
            && w.is_visible()
        {
            let action = if *place == Place::Closed {
                Action::Reopen(Some(*key))
            } else {
                Action::Select(*key)
            };
            w.close();
            emit(&source, Event::Tab(action));
        }
    });
    let rows = list.clone();
    let adj = scroll.vadjustment();
    query.connect_changed(move |q| {
        let filter = q.text().to_lowercase();
        let mut first = None;
        for (i, text) in words.iter().enumerate() {
            let Some(row) = rows.row_at_index(i as i32) else {
                continue;
            };
            let show = matches(&filter, text);
            row.set_visible(show);
            if show && first.is_none() {
                first = Some(row);
            }
        }
        rows.select_row(first.as_ref());
        adj.set_value(0.);
    });
    list.select_row(list.row_at_index(0).as_ref());
    let rows = list.clone();
    query.connect_activate(move |_| {
        if let Some(row) = rows.selected_row()
            && row.is_visible()
        {
            row.activate();
        }
    });
    let controller = gtk::EventControllerKey::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = win.downgrade();
    let focus = query.clone();
    let source = tx.clone();
    controller.connect_key_pressed(move |_, k, _, m| {
        use gdk::ModifierType as M;
        let mods = m & (M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::SHIFT_MASK);
        if mods == (M::ALT_MASK | M::SHIFT_MASK) && matches!(k, gdk::Key::t | gdk::Key::T) {
            if let Some(w) = weak.upgrade() {
                w.close();
                emit(&source, Event::Tab(Action::Reopen(None)));
            }
            return glib::Propagation::Stop;
        }
        let direction = match k {
            gdk::Key::Escape => {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
                return glib::Propagation::Stop;
            }
            gdk::Key::Up => -1,
            gdk::Key::Down => 1,
            _ => return glib::Propagation::Proceed,
        };
        if let Some(row) = list.selected_row() {
            let mut i = row.index() + direction;
            while let Some(next) = list.row_at_index(i) {
                if next.is_visible() {
                    list.select_row(Some(&next));
                    if let Some(bounds) = next.compute_bounds(&list) {
                        scroll
                            .vadjustment()
                            .clamp_page(bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
                    }
                    break;
                }
                i += direction;
            }
        }
        focus.grab_focus_without_selecting();
        glib::Propagation::Stop
    });
    win.add_controller(controller);
    body.append(&ui::label(
        "↑ ↓  Select     Enter  Open     Alt Shift T  Reopen last",
        "minor",
    ));
    win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    win.present();
    query.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_combines_mode_status_and_name() {
        assert!(matches(
            "chatgpt   window pond",
            "window chatgpt pond study draft"
        ));
        assert!(!matches("codex pond", "window chatgpt pond study draft"));
        assert!(matches("", "closed"));
    }
}
