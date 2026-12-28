//! Manage the original draft in place. Listing and reordering operate only on
//! the snapshot, including inert restored paths. Only Inspect can check a file.
use super::{Draft, File, Payload, Rc, gdk, glib};
use crate::{
    icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    prelude::*,
};

#[derive(Clone, Copy)]
enum Action {
    Inspect,
    Earlier,
    Later,
    Remove,
}

fn change<T>(files: &mut Vec<T>, index: usize, action: Action) -> Option<usize> {
    if index >= files.len() {
        return None;
    }
    let to = match action {
        Action::Earlier if index > 0 => index - 1,
        Action::Later if index + 1 < files.len() => index + 1,
        Action::Remove => {
            files.remove(index);
            return Some(index.min(files.len().saturating_sub(1)));
        }
        _ => return None,
    };
    files.swap(to, index);
    Some(to)
}

fn details(file: &File, web: bool) -> String {
    let kind = if web { "UPLOAD" } else { file.kind() };
    let state = if matches!(file.payload, Payload::Recover(_)) {
        "Check file  ·  "
    } else if file.stale {
        "Changed  ·  "
    } else {
        ""
    };
    let size = file.version.as_ref().map_or(file.size, |v| v.2);
    let source = if file.path.is_empty() {
        "Clipboard"
    } else {
        &file.path
    };
    let size = if matches!(file.payload, Payload::Skill | Payload::App) {
        String::new()
    } else {
        format!(
            "  ·  {}",
            glib::format_size_full(size, glib::FormatSizeFlags::IEC_UNITS)
        )
    };
    format!("{state}{kind}{size}  ·  {source}")
}

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    draft: std::rc::Weak<Draft>,
    epoch: u64,
    title: gtk::Label,
    list: gtk::ListBox,
    earlier: gtk::Button,
    later: gtk::Button,
}

impl Panel {
    fn select(&self, index: i32) {
        if let Some(row) = self.list.row_at_index(index) {
            self.list.select_row(Some(&row));
            row.grab_focus();
        }
    }

    fn fill(&self, d: &Draft, selected: usize) {
        while let Some(w) = self.list.first_child() {
            self.list.remove(&w);
        }
        let files = d.files.borrow();
        let pending = files.iter().filter(|f| f.stale).count();
        let product = if d.web.get() { "CHATGPT" } else { "CODEX" };
        let suffix = if pending > 0 {
            format!("   ·   {pending} NEED REVIEW")
        } else {
            String::new()
        };
        self.title.set_text(&format!(
            "{product}    /    ATTACHMENTS    {}{suffix}",
            files.len()
        ));
        for (i, file) in files.iter().enumerate() {
            let line = gtk::Box::new(H, 10);
            line.set_margin_start(10);
            line.set_margin_end(9);
            line.set_margin_top(6);
            line.set_margin_bottom(6);
            line.append(&ui::label(&format!("{:02}", i + 1), "section"));
            let body = gtk::Box::new(V, 2);
            let name = ui::short(&file.name);
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            name.set_tooltip_text(Some(&file.name));
            body.append(&name);
            let detail = details(file, d.web.get());
            let note = ui::short(&detail);
            note.add_css_class(if file.stale { "error" } else { "minor" });
            note.set_tooltip_text(Some(&detail));
            body.append(&note);
            line.append(&body);
            self.list.append(&line);
        }
        self.select(selected as i32);
    }

    fn act(&self, action: Action) {
        let Some(win) = self.window.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        let Some(d) = self.draft.upgrade().filter(|d| {
            d.epoch.get() == self.epoch
                && d.enabled.get()
                && !d.loading.get()
                && d.strip.is_mapped()
                && d.inspector.upgrade().as_ref() == Some(&win)
        }) else {
            return;
        };
        let Some(row) = self.list.selected_row() else {
            return;
        };
        let index = row.index() as usize;
        if matches!(action, Action::Inspect) {
            win.close();
            d.inspect(index);
            return;
        }
        let Some(selected) = change(&mut d.files.borrow_mut(), index, action) else {
            return;
        };
        d.render_strip();
        if d.files.borrow().is_empty() {
            win.close();
        } else {
            self.fill(&d, selected);
        }
    }
}

fn button(text: &str, hint: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b.set_tooltip_text(Some(hint));
    b
}

impl Draft {
    pub(super) fn manage_files(self: &Rc<Self>) {
        if !self.strip.is_mapped()
            || !self.enabled.get()
            || self.loading.get()
            || self.files.borrow().is_empty()
        {
            return;
        }
        if let Some(win) = self.inspector.upgrade().filter(|w| w.is_visible()) {
            win.present();
            return;
        }
        let Some(parent) = self.strip.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let win = gtk::Window::builder()
            .modal(true)
            .destroy_with_parent(true)
            .transient_for(&parent)
            .title("Draft attachments")
            .default_width(582)
            .default_height(386)
            .build();
        win.add_css_class("chat-management-dialog");
        self.inspector.set(Some(&win));
        let body = gtk::Box::new(V, 9);
        body.add_css_class("file-inspect");
        let head = gtk::Box::new(H, 8);
        let title = ui::short("");
        title.add_css_class("section");
        head.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Back to draft  ·  Esc"));
        let weak = win.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);
        let list = gtk::ListBox::new();
        list.add_css_class("action-list");
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_activate_on_single_click(false);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .margin_start(6)
            .margin_top(5)
            .margin_bottom(8)
            .margin_end(13)
            .build();
        let plate = press::plate(&scroll, &list, Style::Panel);
        plate.set_vexpand(true);
        body.append(&plate);
        let hint = ui::label("↑ ↓  Select     Alt ↑ ↓  Move     Enter  Inspect", "minor");
        body.append(&hint);
        let footer = gtk::Box::new(H, 7);
        let earlier = button("UP", "Move earlier  ·  Alt ↑", Style::Key);
        let later = button("DOWN", "Move later  ·  Alt ↓", Style::Key);
        let remove = button(
            "REMOVE",
            "Remove from the draft only  ·  Delete",
            Style::Key,
        );
        let inspect = button("INSPECT", "Review this item  ·  Enter", Style::Primary);
        footer.append(&earlier);
        footer.append(&later);
        footer.append(&remove);
        footer.append(&ui::short(""));
        footer.append(&inspect);
        body.append(&footer);
        let panel = Rc::new(Panel {
            window: win.downgrade(),
            draft: Rc::downgrade(self),
            epoch: self.epoch.get(),
            title,
            list: list.clone(),
            earlier,
            later,
        });
        let weak = Rc::downgrade(&panel);
        list.connect_row_selected(move |list, row| {
            if let Some(p) = weak.upgrade()
                && let Some(row) = row
            {
                p.earlier.set_sensitive(row.index() > 0);
                p.later
                    .set_sensitive(list.row_at_index(row.index() + 1).is_some());
            }
        });
        let weak = Rc::downgrade(&panel);
        list.connect_row_activated(move |list, row| {
            if let Some(p) = weak.upgrade() {
                list.select_row(Some(row));
                p.act(Action::Inspect);
            }
        });
        for (b, action) in [
            (&panel.earlier, Action::Earlier),
            (&panel.later, Action::Later),
            (&remove, Action::Remove),
            (&inspect, Action::Inspect),
        ] {
            let weak = Rc::downgrade(&panel);
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.act(action);
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let p = panel.clone();
        keys.connect_key_pressed(move |_, k, _, mods| {
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            match k {
                gdk::Key::Escape => close.emit_clicked(),
                gdk::Key::Up if alt => p.act(Action::Earlier),
                gdk::Key::Down if alt => p.act(Action::Later),
                gdk::Key::Up | gdk::Key::Down => {
                    if let Some(row) = p.list.selected_row() {
                        p.select(row.index() + if k == gdk::Key::Up { -1 } else { 1 });
                    }
                }
                gdk::Key::Delete => p.act(Action::Remove),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        win.add_controller(keys);
        win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        panel.fill(self, 0);
        win.present();
        panel.select(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moves_keep_selection_and_removal_never_targets_a_neighbor() {
        let mut files = vec!["a", "b", "c"];
        assert_eq!(change(&mut files, 0, Action::Earlier), None);
        assert_eq!(change(&mut files, 2, Action::Later), None);
        assert_eq!(change(&mut files, 1, Action::Later), Some(2));
        assert_eq!(files, ["a", "c", "b"]);
        assert_eq!(change(&mut files, 2, Action::Remove), Some(1));
        assert_eq!(change(&mut files, 2, Action::Remove), None);
        assert_eq!(files, ["a", "c"]);
    }
}
