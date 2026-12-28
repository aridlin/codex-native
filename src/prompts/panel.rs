use super::{
    fields,
    store::{self, Prompt},
};
use crate::{
    icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    path: Option<PathBuf>,
    rows: Rc<RefCell<Vec<Prompt>>>,
    draft: Option<String>,
    insert: Box<dyn Fn(String)>,
}

fn button(name: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(name, "action"), style);
    b
}
fn entry(hint: &str, limit: i32) -> gtk::Entry {
    let e = gtk::Entry::builder()
        .hexpand(true)
        .placeholder_text(hint)
        .max_length(limit)
        .build();
    e.add_css_class("task-search");
    e.update_property(&[gtk::accessible::Property::Label(hint)]);
    e
}
fn message(note: &gtk::Label, msg: &str) {
    note.add_css_class("error");
    note.set_text(msg);
    note.set_tooltip_text(Some(msg));
}
fn text_area(text: &str, edit: bool) -> (gtk::Widget, gtk::TextView) {
    let view = gtk::TextView::builder()
        .editable(edit)
        .cursor_visible(edit)
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .left_margin(12)
        .right_margin(18)
        .top_margin(11)
        .bottom_margin(13)
        .build();
    view.add_css_class("prompt");
    view.buffer().set_text(text);
    view.buffer().set_enable_undo(edit);
    let sc = scroll(&view);
    let frame = press::plate(&sc, &view, Style::Panel);
    frame.set_vexpand(true);
    frame.set_hexpand(true);
    (frame.upcast(), view)
}
fn scroll(w: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(w)
        .hexpand(true)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}
fn keys(body: &gtk::Box, run: impl Fn(gdk::Key, bool) -> bool + 'static) {
    let ctl = gtk::EventControllerKey::new();
    ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
    ctl.connect_key_pressed(move |_, k, _, mods| {
        if mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        run(k, mods.contains(gdk::ModifierType::CONTROL_MASK)).into()
    });
    body.add_controller(ctl);
}

pub(super) fn open(
    parent: &gtk::ApplicationWindow,
    path: Option<PathBuf>,
    rows: Rc<RefCell<Vec<Prompt>>>,
    draft: Option<String>,
    insert: impl Fn(String) + 'static,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .title("Saved prompts")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(702)
        .default_height(440)
        .build();
    let panel = Rc::new(Panel {
        window: window.downgrade(),
        path,
        rows,
        draft,
        insert: Box::new(insert),
    });
    panel.library();
    window.present();
    window
}
impl Panel {
    fn frame(self: &Rc<Self>, title: &str) -> (gtk::Box, gtk::Box) {
        let page = gtk::Box::new(V, 10);
        page.set_margin_start(18);
        page.set_margin_end(18);
        page.set_margin_top(13);
        page.set_margin_bottom(28);
        let head = gtk::Box::new(H, 10);
        head.append(&ui::label("PROMPTS   /", "section"));
        let caption = ui::short(title);
        caption.add_css_class("title");
        head.append(&caption);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close saved prompts"));
        let p = self.clone();
        close.connect_clicked(move |_| p.close());
        head.append(&close);
        page.append(&head);
        (page, head)
    }
    fn show(&self, page: &gtk::Box) {
        if let Some(w) = self.window.upgrade() {
            w.set_child(Some(&press::plate(page, page, Style::Paper)))
        }
    }
    fn close(&self) {
        if let Some(w) = self.window.upgrade() {
            w.close()
        }
    }
    fn apply(&self, text: String) {
        if self.window.upgrade().is_some_and(|w| w.is_visible()) {
            self.close();
            (self.insert)(text)
        }
    }
    fn commit(self: &Rc<Self>, target: Option<usize>, row: Option<Prompt>) -> store::Result<()> {
        let next = store::changed(&self.rows.borrow(), target, row)?;
        if let Some(path) = &self.path {
            store::save(path, &self.rows.borrow(), &next)?;
        }
        self.rows.replace(next);
        self.library();
        Ok(())
    }
    fn library(self: &Rc<Self>) {
        let (page, head) = self.frame(if self.path.is_some() {
            "Saved on this device"
        } else {
            "This session only"
        });
        let from = button("From draft", Style::Key);
        from.set_sensitive(self.draft.is_some());
        from.set_tooltip_text(Some(
            "Start from the current message text, up to 64 KiB. Files stay in the composer.",
        ));
        let p = self.clone();
        from.connect_clicked(move |_| p.edit(None, true));
        let new = button("+ New", Style::Key);
        let p = self.clone();
        new.connect_clicked(move |_| p.edit(None, false));
        head.insert_child_after(&new, head.last_child().unwrap().prev_sibling().as_ref());
        head.insert_child_after(&from, new.prev_sibling().as_ref());
        let search = entry("Find a saved prompt by name or text", 120);
        page.append(&search);
        let columns = gtk::Box::new(H, 10);
        columns.set_vexpand(true);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .build();
        let sc = scroll(&list);
        sc.set_hexpand(false);
        sc.set_width_request(215);
        sc.add_css_class("sidebar");
        columns.append(&sc);
        let right = gtk::Box::new(V, 6);
        right.set_hexpand(true);
        let tag = ui::short("");
        tag.add_css_class("section");
        right.append(&tag);
        let (panel, view) = text_area("", false);
        right.append(&panel);
        columns.append(&right);
        page.append(&columns);
        let foot = gtk::Box::new(H, 8);
        let note = ui::short("↑ ↓  Select    Enter  Insert");
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        foot.append(&note);
        let remove = button("Delete", Style::Key);
        let edit = button("Edit", Style::Key);
        let insert = button("Insert", Style::Primary);
        for b in [&remove, &edit, &insert] {
            foot.append(b)
        }
        page.append(&foot);
        let p = self.clone();
        let buttons = [remove.clone(), edit.clone(), insert.clone()];
        list.connect_row_selected(move |_, row| {
            let rows = p.rows.borrow();
            let item = row.and_then(|r| rows.get(r.index() as usize));
            for b in &buttons {
                b.set_sensitive(item.is_some())
            }
            if let Some(x) = item {
                let n = fields::names(&x.text).len();
                let suffix = match n {
                    0 => String::new(),
                    1 => "  ·  1 field".into(),
                    n => format!("  ·  {n} fields"),
                };
                tag.set_text(&format!("{}{suffix}", x.name));
                tag.set_tooltip_text(Some(&x.name));
                view.buffer().set_text(&x.text);
                let mut start = view.buffer().start_iter();
                view.scroll_to_iter(&mut start, 0., true, 0., 0.);
                note.set_text(if n > 0 {
                    "Enter  Fill in fields"
                } else {
                    "↑ ↓  Select    Enter  Insert"
                });
            } else {
                tag.set_text(if rows.is_empty() {
                    "No prompts yet"
                } else {
                    "No matches"
                });
                tag.set_tooltip_text(None);
                let welcome = concat!(
                    "Start with a blank prompt or use your current draft.\n\n",
                    "Add {{topic}} or {{audience}} to fill in details each time."
                );
                view.buffer().set_text(if rows.is_empty() {
                    welcome
                } else {
                    "Try a different search."
                });
                note.set_text("Inserts text without sending.");
            }
        });
        for (i, prompt) in self.rows.borrow().iter().enumerate() {
            let l = ui::short(&prompt.name);
            l.set_tooltip_text(Some(&prompt.name));
            list.append(&l);
            list.row_at_index(i as i32).unwrap().set_height_request(36);
        }
        let p = self.clone();
        let results = list.clone();
        search.connect_changed(move |q| {
            let query = q.text().trim().to_lowercase();
            let mut first = None;
            for (i, r) in p.rows.borrow().iter().enumerate() {
                let Some(row) = results.row_at_index(i as i32) else {
                    continue;
                };
                let visible = r.matches(&query);
                row.set_visible(visible);
                if visible && first.is_none() {
                    first = Some(row)
                }
            }
            results.select_row(first.as_ref());
            sc.vadjustment().set_value(0.);
        });
        if let Some(first) = list.row_at_index(0) {
            list.select_row(Some(&first));
        } else {
            list.emit_by_name::<()>("row-selected", &[&Option::<gtk::ListBoxRow>::None]);
        }
        for (b, action) in [(remove, 0), (edit, 1), (insert.clone(), 2)] {
            let l = list.downgrade();
            let p = self.clone();
            b.connect_clicked(move |_| {
                if let Some(row) = l
                    .upgrade()
                    .and_then(|l| l.selected_row())
                    .filter(|r| r.is_visible())
                {
                    let i = row.index() as usize;
                    match action {
                        0 => p.delete(i),
                        1 => p.edit(Some(i), false),
                        _ => p.choose(i),
                    }
                }
            });
        }
        let p = self.clone();
        let field = search.clone();
        keys(&page, move |k, ctrl| {
            match k {
                gdk::Key::Escape => p.close(),
                gdk::Key::n if ctrl => p.edit(None, false),
                gdk::Key::Return | gdk::Key::KP_Enter
                    if ctrl || field.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) =>
                {
                    if insert.is_sensitive() {
                        insert.emit_clicked()
                    }
                }
                gdk::Key::Up | gdk::Key::Down if !ctrl => {
                    let step = if k == gdk::Key::Down { 1 } else { -1 };
                    let mut pos = list.selected_row().map_or(-1, |r| r.index()) + step;
                    while pos >= 0
                        && let Some(row) = list.row_at_index(pos)
                    {
                        if row.is_visible() {
                            list.select_row(Some(&row));
                            if let Some(b) = row.compute_bounds(&list)
                                && let Some(a) = list.adjustment()
                            {
                                a.clamp_page(b.y() as f64, (b.y() + b.height()) as f64)
                            }
                            break;
                        }
                        pos += step;
                    }
                }
                _ => return false,
            }
            true
        });
        self.show(&page);
        search.grab_focus();
    }

    fn cancel(self: &Rc<Self>) -> gtk::Button {
        let cancel = button("Cancel", Style::Key);
        let p = self.clone();
        cancel.connect_clicked(move |_| p.library());
        cancel
    }
    fn edit(self: &Rc<Self>, i: Option<usize>, draft: bool) {
        let (page, _) = self.frame(if i.is_some() {
            "Edit prompt"
        } else {
            "New prompt"
        });
        let name = entry("Prompt name", 80);
        let existing = i.map(|i| self.rows.borrow()[i].clone());
        if let Some(row) = &existing {
            name.set_text(&row.name)
        }
        page.append(&name);
        page.append(&ui::label(
            "Write {{topic}} for a fill-in field. Reuse its name to repeat the answer.",
            "minor",
        ));
        let initial = if draft {
            self.draft.as_deref().unwrap_or_default()
        } else {
            existing.as_ref().map_or("", |r| r.text.as_str())
        };
        let (frame, view) = text_area(initial, true);
        page.append(&frame);
        let foot = gtk::Box::new(H, 8);
        let note = ui::short(if self.path.is_some() {
            "Local plain text  ·  Ctrl S to save"
        } else {
            "Session only  ·  Ctrl S to save"
        });
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        foot.append(&note);
        foot.append(&self.cancel());
        let save = button("Save", Style::Primary);
        foot.append(&save);
        page.append(&foot);
        let p = self.clone();
        let title = name.clone();
        let editor = view.clone();
        save.connect_clicked(move |_| {
            let result = if editor.buffer().char_count() as usize > store::MAX {
                Err("Keep the prompt under 64 KiB.")
            } else {
                Prompt::new(&title.text(), &ui::content(&editor))
                    .and_then(|row| p.commit(i, Some(row)))
            };
            if let Err(e) = result {
                message(&note, e)
            }
        });
        let focus = view.downgrade();
        name.connect_activate(move |_| {
            if let Some(view) = focus.upgrade() {
                view.grab_focus();
            }
        });
        let p = self.clone();
        keys(&page, move |k, ctrl| {
            match k {
                gdk::Key::Escape => p.library(),
                gdk::Key::s if ctrl => save.emit_clicked(),
                _ => return false,
            }
            true
        });
        self.show(&page);
        name.grab_focus();
    }
    fn delete(self: &Rc<Self>, i: usize) {
        let (page, _) = self.frame("Delete saved prompt?");
        let row = self.rows.borrow()[i].clone();
        let name = ui::short(&row.name);
        name.add_css_class("section");
        page.append(&name);
        let (frame, _) = text_area(&row.text, false);
        page.append(&frame);
        let foot = gtk::Box::new(H, 8);
        let note = ui::short("Existing chats and drafts will stay as they are.");
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        foot.append(&note);
        let cancel = self.cancel();
        foot.append(&cancel);
        let delete = button("Delete prompt", Style::Danger);
        foot.append(&delete);
        let p = self.clone();
        delete.connect_clicked(move |_| {
            if let Err(e) = p.commit(Some(i), None) {
                message(&note, e)
            }
        });
        page.append(&foot);
        let p = self.clone();
        keys(&page, move |k, _| {
            if k == gdk::Key::Escape {
                p.library();
                true
            } else {
                false
            }
        });
        self.show(&page);
        cancel.grab_focus();
    }
    fn choose(self: &Rc<Self>, i: usize) {
        let row = self.rows.borrow()[i].clone();
        let names = fields::names(&row.text);
        if names.is_empty() {
            return self.apply(row.text);
        }
        let (page, _) = self.frame(&row.name);
        page.append(&ui::label(
            "Fill in the fields for this draft. Values are not saved to the library.",
            "minor",
        ));
        let split = gtk::Box::new(H, 10);
        let form = gtk::Box::new(V, 6);
        let mut entries = vec![];
        for name in names {
            let title = ui::short(name);
            title.set_tooltip_text(Some(name));
            title.add_css_class("section");
            form.append(&title);
            let e = entry(name, 4096);
            form.append(&e);
            entries.push((name.to_owned(), e));
        }
        let sc = scroll(&form);
        sc.set_hexpand(false);
        sc.set_width_request(245);
        split.append(&sc);
        let (panel, preview) = text_area(&row.text, false);
        split.append(&panel);
        page.append(&split);
        let foot = gtk::Box::new(H, 8);
        let note = ui::short("Ctrl Enter to insert");
        note.add_css_class("minor");
        note.add_css_class("task-footnote");
        foot.append(&note);
        foot.append(&self.cancel());
        let raw = button("As written", Style::Key);
        raw.set_tooltip_text(Some("Insert the original prompt, including the braces."));
        let p = self.clone();
        let original = row.text.clone();
        raw.connect_clicked(move |_| p.apply(original.clone()));
        foot.append(&raw);
        let insert = button("Insert", Style::Primary);
        let p = self.clone();
        let initial = entries[0].1.clone();
        let values: Vec<_> = entries
            .iter()
            .map(|(name, e)| (name.clone(), e.downgrade()))
            .collect();
        let read = move |sample: bool| {
            let answers = values
                .iter()
                .map(|(name, field)| {
                    let mut value = field
                        .upgrade()
                        .map(|f| f.text().to_string())
                        .unwrap_or_default();
                    if sample && value.trim().is_empty() {
                        value = format!("{{{{{name}}}}}")
                    }
                    (name.clone(), value)
                })
                .collect::<Vec<_>>();
            fields::fill(&row.text, &answers)
        };
        let read = Rc::new(read);
        for (i, (_, e)) in entries.iter().enumerate() {
            let next = entries.get(i + 1).map(|(_, e)| e.downgrade());
            let ok = insert.downgrade();
            e.connect_activate(move |_| {
                if let Some(next) = next.as_ref().and_then(|n| n.upgrade()) {
                    next.grab_focus();
                } else if let Some(b) = ok.upgrade() {
                    b.emit_clicked()
                }
            });
            let read = read.clone();
            let text = preview.buffer();
            let hint = note.clone();
            e.connect_changed(move |_| match read(true) {
                Ok(s) => {
                    text.set_text(&s);
                    hint.remove_css_class("error");
                    hint.set_text("Ctrl Enter to insert");
                    hint.set_tooltip_text(None);
                }
                Err(e) => {
                    text.set_text("");
                    message(&hint, e)
                }
            });
        }
        insert.connect_clicked(move |_| match read(false) {
            Ok(text) => p.apply(text),
            Err(e) => message(&note, e),
        });
        foot.append(&insert);
        page.append(&foot);
        let p = self.clone();
        keys(&page, move |k, ctrl| {
            match k {
                gdk::Key::Escape => p.library(),
                gdk::Key::Return | gdk::Key::KP_Enter if ctrl => insert.emit_clicked(),
                _ => return false,
            }
            true
        });
        self.show(&page);
        initial.grab_focus();
    }
}
