//! A browser-local, ordered selection. Search can show one file on many
//! lines. Those checkboxes all represent the same workspace-relative path.
use super::{Browser, INVALID, Selection, contents, icon, ui};
use crate::{
    attachments::MAX_FILES,
    press::{self, Style},
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

type Checks = Vec<(PathBuf, glib::WeakRef<gtk::CheckButton>)>;

pub(super) struct Picks {
    pub items: RefCell<Vec<(u64, Selection)>>,
    checks: RefCell<Checks>,
    serial: Cell<u64>,
    updating: Cell<bool>,
    pub busy: Cell<bool>,
    bar: gtk::Box,
    summary: gtk::MenuButton,
    review: gtk::Box,
    clear: gtk::Button,
    attach: gtk::Button,
}

impl Picks {
    pub fn new(folder: &gtk::Box) -> Self {
        let bar = gtk::Box::new(H, 6);
        bar.set_visible(false);
        let summary = gtk::MenuButton::new();
        summary.set_hexpand(true);
        summary.set_tooltip_text(Some("Review selected paths across folders and filters"));
        let pop = gtk::Popover::new();
        let review = gtk::Box::new(V, 3);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&review)
            .min_content_width(276)
            .propagate_natural_height(true)
            .max_content_height(236)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        pop.set_child(Some(&scroll));
        summary.set_popover(Some(&pop));
        bar.append(&summary);
        let clear = gtk::Button::with_label("Clear");
        clear.set_tooltip_text(Some("Clear selected files"));
        bar.append(&clear);
        let attach = gtk::Button::new();
        press::key(&attach, &ui::label("ATTACH", "action"), Style::Primary);
        attach.set_tooltip_text(Some("Attach selected files to your draft"));
        bar.append(&attach);
        folder.append(&bar);
        Self {
            items: RefCell::default(),
            checks: RefCell::default(),
            serial: Cell::new(0),
            updating: Cell::new(false),
            busy: Cell::new(false),
            bar,
            summary,
            review,
            clear,
            attach,
        }
    }
    fn contains(&self, path: &Path) -> bool {
        self.items.borrow().iter().any(|(_, s)| s.relative == path)
    }
}

impl Browser {
    pub(super) fn feedback(&self, message: &str, error: bool) {
        self.status.set_text(message);
        self.status.set_tooltip_text(Some(message));
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
    }
    pub(super) fn bind_picks(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.picks.attach.connect_clicked(move |_| {
            let Some(b) = weak.upgrade() else {
                return;
            };
            let items = b.picks.items.borrow();
            if items.is_empty() || items.iter().any(|(_, s)| s.location.is_none()) {
                return;
            }
            b.submit(items.iter().map(|(_, s)| s.clone()).collect());
        });
        let weak = Rc::downgrade(self);
        self.picks.clear.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.picks.items.borrow_mut().clear();
                b.sync_picks();
                b.focus();
            }
        });
    }
    pub(super) fn checkbox(self: &Rc<Self>, sel: Selection) -> gtk::CheckButton {
        let button = gtk::CheckButton::new();
        let name = format!("Select {}", sel.relative.display());
        button.set_tooltip_text(Some(&name));
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        button.set_active(self.picks.contains(&sel.relative));
        button.set_sensitive(
            !self.picks.busy.get()
                && (button.is_active() || self.picks.items.borrow().len() < MAX_FILES),
        );
        let mut checks = self.picks.checks.borrow_mut();
        checks.retain(|(_, c)| c.upgrade().is_some());
        checks.push((sel.relative.clone(), button.downgrade()));
        let weak = Rc::downgrade(self);
        button.connect_toggled(move |check| {
            let Some(b) = weak.upgrade() else { return };
            if b.picks.updating.get() || b.picks.busy.get() {
                return;
            }
            if check.is_active() {
                b.pick(sel.clone());
            } else {
                b.unpick(&sel.relative);
            }
        });
        button
    }
    fn unpick(self: &Rc<Self>, path: &Path) {
        self.picks
            .items
            .borrow_mut()
            .retain(|(_, s)| s.relative != path);
        self.sync_picks();
    }
    fn pick(self: &Rc<Self>, selection: Selection) {
        let p = &self.picks;
        if p.items.borrow().len() >= MAX_FILES {
            self.feedback("Select up to 16 files.", true);
            self.sync_picks();
            return;
        }
        let ticket = p.serial.get().wrapping_add(1);
        p.serial.set(ticket);
        p.items.borrow_mut().push((ticket, selection.clone()));
        self.sync_picks();
        // Content matches already carry the version used for their snippet.
        // For ordinary listings capture metadata on selection, off the GTK
        // thread. Never substitute newer metadata after a search or rescan.
        if selection.location.is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || snapshot(&selection)).await;
            let Some(b) = weak.upgrade() else {
                return;
            };
            let mut items = b.picks.items.borrow_mut();
            let Some(index) = items.iter().position(|(id, _)| *id == ticket) else {
                return;
            };
            match result {
                Ok(Ok(version)) => items[index].1.location = Some((0, version)),
                _ => {
                    let (_, s) = items.remove(index);
                    b.feedback(
                        &format!("Cannot select {}. Refresh Files.", s.relative.display()),
                        true,
                    );
                }
            }
            drop(items);
            b.sync_picks();
        });
    }
    pub(super) fn sync_picks(self: &Rc<Self>) {
        let p = &self.picks;
        p.updating.set(true);
        let busy = p.busy.get();
        let items = p.items.borrow();
        let full = items.len() >= MAX_FILES;
        p.checks.borrow_mut().retain(|(path, c)| {
            let Some(button) = c.upgrade() else {
                return false;
            };
            let picked = p.contains(path);
            button.set_active(picked);
            button.set_sensitive(!busy && (!full || picked));
            true
        });
        p.updating.set(false);
        let count = items.len();
        p.bar.set_visible(count != 0);
        p.bar.set_sensitive(!busy);
        p.summary.set_label(&format!("{count} selected"));
        p.attach
            .set_sensitive(items.iter().all(|(_, s)| s.location.is_some()));
        while let Some(row) = p.review.first_child() {
            p.review.remove(&row);
        }
        for (_, s) in items.iter() {
            let row = gtk::Box::new(H, 4);
            let name = s.relative.to_string_lossy();
            let label = ui::short(&name);
            label.set_tooltip_text(Some(&name));
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            row.append(&label);
            let remove = icon("window-close-symbolic", &format!("Remove {name}"));
            let weak = Rc::downgrade(self);
            let path = s.relative.clone();
            remove.connect_clicked(move |_| {
                if let Some(b) = weak.upgrade() {
                    b.unpick(&path);
                }
            });
            row.append(&remove);
            p.review.append(&row);
        }
    }
}

fn snapshot(s: &Selection) -> Result<contents::Version, String> {
    let file = s.root.entry(&s.relative)?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(INVALID.into());
    }
    Ok(contents::Version::from(&meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_file_requires_its_original_version() {
        let path = std::env::temp_dir().join(format!("pick-{}", glib::uuid_string_random()));
        std::fs::write(&path, "before").unwrap();
        let mut selection = Selection::for_path(&path).unwrap();
        selection.location = Some((0, snapshot(&selection).unwrap()));
        assert!(selection.clone().open().is_ok());
        std::fs::write(&path, "changed").unwrap();
        assert!(selection.open().is_err());
        std::fs::remove_file(path).unwrap();
    }
}
