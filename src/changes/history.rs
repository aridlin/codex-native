//! Commits share the Changes window and patch reader. History has no
//! staging controls or editable selections.
use super::{Dialog, H, Selection, V, git::history::Commit, key};
use crate::{press, ui};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) struct Mode {
    pub active: Cell<bool>,
    pub commits: RefCell<Vec<Commit>>,
    pub switch: gtk::Button,
    pub copy: gtk::Button,
    id: RefCell<Option<String>>,
    heading: gtk::Label,
    switch_text: gtk::Label,
    other_filter: RefCell<String>,
}
impl Mode {
    pub fn new(heading: gtk::Label) -> Self {
        let switch = gtk::Button::new();
        let switch_text = ui::label("HISTORY", "action");
        press::key(&switch, &switch_text, press::Style::Key);
        switch.set_tooltip_text(Some(
            "Switch between changes and the last 200 commits  ·  Ctrl L",
        ));
        let copy = key("COPY HASH", press::Style::Key);
        copy.set_visible(false);
        copy.set_sensitive(false);
        Self {
            active: Cell::default(),
            commits: RefCell::default(),
            switch,
            copy,
            id: RefCell::default(),
            heading,
            switch_text,
            other_filter: RefCell::default(),
        }
    }
    pub fn clear(&self) {
        self.id.take();
        self.copy.set_sensitive(false);
        self.copy.set_tooltip_text(None);
    }
}
pub(super) fn row(commit: &Commit) -> gtk::Box {
    let row = gtk::Box::new(V, 3);
    row.set_margin_top(5);
    row.set_margin_bottom(5);
    row.set_tooltip_text(Some(&format!(
        "{}\n{}\n{}",
        commit.subject,
        commit.detail(),
        commit.id
    )));
    row.append(&ui::short(&commit.subject));
    let meta = gtk::Box::new(H, 10);
    meta.append(&ui::label(&commit.id[..8], "section"));
    let date = ui::short(&commit.date);
    date.add_css_class("minor");
    meta.append(&date);
    row.append(&meta);
    row
}

impl Dialog {
    pub(super) fn bind_history(self: &Rc<Self>, list: &gtk::ListView) {
        let nav = gtk::EventControllerKey::new();
        nav.set_propagation_phase(gtk::PropagationPhase::Capture);
        let link = Rc::downgrade(self);
        let view = list.downgrade();
        nav.connect_key_pressed(move |_, key, _, _| {
            let Some(d) = link.upgrade().filter(|d| d.history.active.get()) else {
                return glib::Propagation::Proceed;
            };
            let step = match key {
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                gdk::Key::Page_Up => -5,
                gdk::Key::Page_Down => 5,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(last) = d.store.n_items().checked_sub(1)
                && let Some(view) = view.upgrade()
            {
                let pos = d.selection.selected().saturating_add_signed(step).min(last);
                d.selection.set_selected(pos);
                view.scroll_to(pos, gtk::ListScrollFlags::empty(), None);
            }
            glib::Propagation::Stop
        });
        self.filter.add_controller(nav);
        self.refresh
            .bind_property("sensitive", &self.history.switch, "sensitive")
            .sync_create()
            .build();
        let link = Rc::downgrade(self);
        self.history.switch.connect_clicked(move |_| {
            if let Some(d) = link.upgrade() {
                d.toggle_history();
            }
        });
        let link = Rc::downgrade(self);
        self.history.copy.connect_clicked(move |b| {
            if let Some(d) = link.upgrade()
                && let Some(id) = d.history.id.borrow().as_ref()
            {
                b.clipboard().set_text(id);
                d.status
                    .set_text(&format!("Copied full hash  ·  {}", &id[..8]));
            }
        });
    }
    pub(super) fn toggle_history(self: &Rc<Self>) {
        if !self.refresh.is_sensitive() {
            return;
        }
        let h = &self.history;
        let active = !h.active.get();
        self.listing.take();
        self.store.remove_all();
        h.active.set(active);
        h.heading.set_text(if active {
            "GIT    /    HISTORY"
        } else {
            "GIT    /    CHANGES"
        });
        h.switch_text
            .set_text(if active { "CHANGES" } else { "HISTORY" });
        h.copy.set_visible(active);
        self.copy.set_visible(!active);
        self.stage.set_visible(!active);
        self.commit.set_visible(!active);
        self.refresh.set_tooltip_text(Some(if active {
            "Refresh recent commits  ·  F5"
        } else {
            "Refresh worktree  ·  F5"
        }));
        self.filter.set_placeholder_text(Some(if active {
            "Filter commits"
        } else {
            "Filter paths or groups"
        }));
        self.filter.set_tooltip_text(
            active.then_some("Search subjects, authors, dates or hashes  ·  ↑ ↓ to select"),
        );
        let other = h.other_filter.replace(self.filter.text().to_string());
        self.filter.set_text(&other);
        self.reload();
        self.filter.grab_focus();
    }

    pub(super) fn filter_commits(self: &Rc<Self>, needle: &str) {
        let rows = self.history.commits.borrow();
        let found: Vec<_> = rows
            .iter()
            .filter(|row| row.matches(needle))
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.store.splice(0, self.store.n_items(), &found);
        self.count
            .set_text(&format!("{} / {} recent commits", found.len(), rows.len()));
        if rows.is_empty() {
            self.note("This branch has no commits yet.")
        } else if found.is_empty() {
            self.note("No matches in the last 200 commits.")
        } else {
            // GtkSingleSelection may preserve the index across replacements.
            self.selection.set_selected(0);
            self.inspect(0);
        }
    }
    pub(super) fn inspect_commit(self: &Rc<Self>, commit: Commit) {
        let Some(root) = self.listing.borrow().as_ref().map(|s| s.root.clone()) else {
            return;
        };
        let n = self.next();
        self.note("Reading committed files…");
        let link = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(100)).await;
            if link.upgrade().is_none_or(|d| d.epoch.get() != n) {
                return;
            }
            let item = commit.clone();
            let result = gio::spawn_blocking(move || item.patch(&root))
                .await
                .unwrap_or(Err("Unable to read this patch."));
            let Some(d) = link.upgrade().filter(|d| d.epoch.get() == n) else {
                return;
            };
            d.clear();
            let subject = ui::short(&commit.subject);
            subject.set_tooltip_text(Some(&commit.subject));
            subject.add_css_class("title");
            d.preview.append(&subject);
            let detail = ui::short(&commit.detail());
            detail.set_tooltip_text(Some(&commit.detail()));
            detail.add_css_class("minor");
            detail.set_margin_bottom(6);
            d.preview.append(&detail);
            d.history.copy.set_sensitive(true);
            d.history.copy.set_tooltip_text(Some(&commit.id));
            d.history.id.replace(Some(commit.id.clone()));
            d.status.set_text(&commit.id[..8]);
            match result {
                Ok(Some((raw, review))) => {
                    d.status
                        .set_text(&format!("{}   ·   {}", &commit.id[..8], review.summary()));
                    d.selected.replace(Some(Selection {
                        path: None,
                        raw,
                        edit: None,
                        hunks: None,
                    }));
                    d.open.set_sensitive(true);
                    d.preview.append(&review.widget(d.comments.clone()));
                }
                empty => {
                    let label = ui::label(
                        empty.err().unwrap_or("No file changes in this commit."),
                        "minor",
                    );
                    label.set_width_chars(1);
                    label.set_wrap(true);
                    label.set_vexpand(true);
                    label.set_xalign(0.5);
                    d.preview.append(&label);
                }
            }
        });
    }
}
