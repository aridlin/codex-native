//! Current repository state, distinct from edits recorded in the chat.
mod commit;
mod git;
mod history;
mod hunks;
mod worktrees;
use git::index::{Edit, Hunks};
pub use worktrees::Target;

use crate::{Client, Event, emit, icons, press, ui};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

#[derive(Default)]
pub struct State(glib::WeakRef<gtk::Window>);
impl State {
    pub fn reset(&self) {
        if let Some(window) = self.0.upgrade() {
            window.close();
        }
        self.0.set(None);
    }
}
impl Client {
    pub fn open_changes(&self) {
        if !self.foreground || self.web.active {
            return;
        }
        if let Some(window) = self
            .active
            .git_changes
            .0
            .upgrade()
            .filter(|w| w.is_visible())
        {
            window.present();
            return;
        }
        let folder = PathBuf::from(&self.active.path);
        if !folder.is_absolute() {
            self.ui.message(
                "Choose a project or open a Codex chat with a folder first.",
                false,
            );
            return;
        }
        let window = gtk::Window::builder()
            .title("Git changes")
            .transient_for(&self.ui.window)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(790)
            .default_height(490)
            .build();
        self.active.git_changes.0.set(Some(&window));
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(14);
        body.set_margin_end(14);
        body.set_margin_top(12);
        body.set_margin_bottom(12);
        window.set_child(Some(&body));
        let top = gtk::Box::new(H, 10);
        let heading = ui::label("GIT    /    CHANGES", "section");
        top.append(&heading);
        let history = history::Mode::new(heading);
        let branch = ui::short("Reading repository…");
        branch.add_css_class("title");
        let refresh = key("REFRESH", press::Style::Key);
        refresh.set_tooltip_text(Some("Refresh worktree  ·  F5"));
        let commit = key("COMMIT…", press::Style::Key);
        commit.set_sensitive(false);
        let stage = gtk::Button::new();
        let action = ui::label("STAGE", "action");
        press::key(&stage, &action, press::Style::Key);
        stage.set_sensitive(false);
        top.append(&branch);
        top.append(&history.switch);
        top.append(&commit);
        top.append(&stage);
        top.append(&refresh);
        body.append(&top);

        let pane = gtk::Box::new(H, 10);
        pane.add_css_class("preview");
        pane.set_vexpand(true);
        let side = gtk::Box::new(V, 7);
        side.add_css_class("explorer");
        side.set_width_request(242);
        side.set_hexpand(false);
        let filter = gtk::SearchEntry::new();
        filter.set_width_chars(4);
        filter.set_hexpand(true);
        filter.set_placeholder_text(Some("Filter paths or groups"));
        side.append(&filter);
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        selection.set_autoselect(false);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(|_, object| {
            let Some(item) = object.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(value) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            if let Ok(commit) = value.try_borrow::<git::history::Commit>() {
                item.set_child(Some(&history::row(&commit)));
                return;
            }
            let entry = value.borrow::<git::Entry>();
            let row = gtk::Box::new(V, 1);
            row.set_margin_top(4);
            row.set_margin_bottom(4);
            let name = ui::short(&entry.title());
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            row.set_tooltip_text(Some(&entry.title()));
            row.append(&name);
            let note = format!("{}   {}", entry.status, entry.group.name());
            row.append(&ui::label(
                &note,
                if entry.group == git::Group::Conflict {
                    "error"
                } else {
                    "minor"
                },
            ));
            item.set_child(Some(&row));
        });
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list.set_single_click_activate(true);
        list.add_css_class("file-list");
        side.append(
            &gtk::ScrolledWindow::builder()
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&list)
                .build(),
        );
        let count = ui::short("");
        count.add_css_class("minor");
        side.append(&count);
        pane.append(&side);
        let preview = gtk::Box::new(V, 0);
        preview.set_hexpand(true);
        pane.append(&preview);
        let plate = press::plate(&pane, &list, press::Style::Field);
        plate.set_vexpand(true);
        body.append(&plate);

        let bottom = gtk::Box::new(H, 8);
        let close = key("CLOSE", press::Style::Key);
        let status = ui::short("");
        status.add_css_class("minor");
        let copy = icons::button("edit-copy-symbolic");
        copy.set_tooltip_text(Some("Copy repository-relative path"));
        let hunks = key("HUNKS…", press::Style::Key);
        hunks.set_visible(false);
        let open = key("OPEN IN PREVIEW", press::Style::Primary);
        for b in [&copy, &open] {
            b.set_sensitive(false);
        }
        bottom.append(&close);
        let trees = key("WORKTREES", press::Style::Key);
        trees.set_tooltip_text(Some("Open or create a Git worktree  ·  Ctrl T"));
        let weak = window.downgrade();
        let tx = self.active.tx.clone();
        trees.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
                emit(&tx, Event::Worktrees);
            }
        });
        refresh
            .bind_property("sensitive", &trees, "sensitive")
            .sync_create()
            .build();
        bottom.append(&trees);
        bottom.append(&status);
        bottom.append(&history.copy);
        bottom.append(&hunks);
        bottom.append(&copy);
        bottom.append(&open);
        body.append(&bottom);

        let dialog = Rc::new(Dialog {
            comments: self.comment_target(),
            folder,
            history,
            selection: selection.clone(),
            commit,
            mode: self.ui.mode.downgrade(),
            message: gtk::TextBuffer::new(None),
            refresh,
            branch,
            stage,
            action,
            hunks,
            filter,
            store,
            count,
            status,
            preview,
            copy,
            open,
            listing: RefCell::default(),
            selected: RefCell::default(),
            epoch: Cell::default(),
        });
        let link = Rc::downgrade(&dialog);
        let weak = window.downgrade();
        dialog.bind_history(&list);
        dialog.hunks.connect_clicked(move |_| {
            if let Some(d) = link.upgrade()
                && let Some(w) = weak.upgrade()
            {
                d.pick_hunk(&w);
            }
        });
        let link = Rc::downgrade(&dialog);
        let weak = window.downgrade();
        dialog.commit.connect_clicked(move |_| {
            if let Some(d) = link.upgrade()
                && let Some(w) = weak.upgrade()
            {
                d.review_commit(&w);
            }
        });
        let link = Rc::downgrade(&dialog);
        let weak = window.downgrade();
        dialog.stage.connect_clicked(move |_| {
            if let Some(d) = link.upgrade()
                && let Some(w) = weak.upgrade()
            {
                d.confirm(&w);
            }
        });
        let link = Rc::downgrade(&dialog);
        dialog.refresh.connect_clicked(move |_| {
            if let Some(d) = link.upgrade() {
                d.reload()
            }
        });
        let link = Rc::downgrade(&dialog);
        dialog.filter.connect_changed(move |_| {
            if let Some(d) = link.upgrade() {
                d.populate()
            }
        });
        let link = Rc::downgrade(&dialog);
        selection.connect_selected_notify(move |s| {
            if let Some(d) = link.upgrade() {
                d.inspect(s.selected());
            }
        });
        let link = Rc::downgrade(&dialog);
        list.connect_activate(move |_, i| {
            if let Some(d) = link.upgrade() {
                d.inspect(i)
            }
        });
        let link = Rc::downgrade(&dialog);
        dialog.filter.connect_activate(move |_| {
            if let Some(d) = link.upgrade() {
                if d.history.active.get() {
                    d.inspect(selection.selected());
                } else {
                    selection.set_selected(0);
                    d.inspect(0)
                }
            }
        });
        let link = Rc::downgrade(&dialog);
        dialog.copy.connect_clicked(move |b| {
            if let Some(d) = link.upgrade()
                && let Some(s) = d.selected.borrow().as_ref()
                && let Some(text) = s.path.as_ref().and_then(|p| p.to_str())
            {
                b.clipboard().set_text(text);
                d.status.set_text("Copied relative path");
            }
        });
        let link = Rc::downgrade(&dialog);
        let weak = window.downgrade();
        let tx = self.active.tx.clone();
        dialog.open.connect_clicked(move |_| {
            if let Some(d) = link.upgrade()
                && let Some(w) = weak.upgrade()
                && let Some(s) = d.selected.take()
            {
                w.close();
                emit(&tx, Event::Diff(s.raw));
            }
        });
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = window.downgrade();
        let link = Rc::downgrade(&dialog);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(d) = link.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if weak
                .upgrade()
                .is_some_and(|w| crate::patch::captures(&w, key))
            {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Escape => {
                    if let Some(w) = weak.upgrade() {
                        w.close()
                    }
                }
                gdk::Key::F5 if d.refresh.is_sensitive() => d.reload(),
                gdk::Key::t
                    if state.contains(gdk::ModifierType::CONTROL_MASK) && trees.is_sensitive() =>
                {
                    trees.emit_clicked()
                }
                gdk::Key::l
                    if state.contains(gdk::ModifierType::CONTROL_MASK)
                        && d.refresh.is_sensitive() =>
                {
                    d.toggle_history()
                }
                gdk::Key::h
                    if state.contains(gdk::ModifierType::CONTROL_MASK) && d.hunks.is_visible() =>
                {
                    if let Some(w) = weak.upgrade() {
                        d.pick_hunk(&w);
                    }
                }
                gdk::Key::f if state.contains(gdk::ModifierType::CONTROL_MASK) => {
                    d.filter.grab_focus();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        window.present();
        dialog.filter.grab_focus();
        dialog.reload();
        // Keep only this strong reference, owned by the toplevel. Pending
        // readers cannot revive a closed dialog or cross a chat switch.
        window.connect_hide(move |_| {
            dialog.next();
        });
    }
}
fn key(text: &str, style: press::Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(text, "action"), style);
    b
}
struct Dialog {
    comments: crate::patch::Target,
    folder: PathBuf,
    history: history::Mode,
    selection: gtk::SingleSelection,
    commit: gtk::Button,
    mode: glib::WeakRef<gtk::DropDown>,
    message: gtk::TextBuffer,
    refresh: gtk::Button,
    branch: gtk::Label,
    stage: gtk::Button,
    action: gtk::Label,
    hunks: gtk::Button,
    filter: gtk::SearchEntry,
    store: gio::ListStore,
    count: gtk::Label,
    status: gtk::Label,
    preview: gtk::Box,
    copy: gtk::Button,
    open: gtk::Button,
    listing: RefCell<Option<git::Snapshot>>,
    selected: RefCell<Option<Selection>>,
    epoch: Cell<u64>,
}
struct Selection {
    path: Option<PathBuf>,
    raw: String,
    edit: Option<Edit>,
    hunks: Option<Hunks>,
}
impl Dialog {
    fn next(&self) -> u64 {
        let n = self.epoch.get().wrapping_add(1);
        self.epoch.set(n);
        n
    }
    fn clear(&self) {
        self.selected.take();
        self.history.clear();
        self.action.set_text("STAGE");
        self.stage.set_sensitive(false);
        self.hunks.set_visible(false);
        self.stage.set_tooltip_text(None);
        self.open.set_sensitive(false);
        self.copy.set_sensitive(false);
        while let Some(w) = self.preview.first_child() {
            self.preview.remove(&w)
        }
        self.status.set_text("");
        self.status.set_tooltip_text(None);
    }
    fn note(&self, msg: &str) {
        self.clear();
        let label = ui::label(msg, "minor");
        label.set_width_chars(1);
        label.set_wrap(true);
        label.set_xalign(0.5);
        label.set_justify(gtk::Justification::Center);
        label.set_vexpand(true);
        self.preview.append(&label);
    }
    fn reload(self: &Rc<Self>) {
        self.reload_with(None);
    }
    fn reload_with(self: &Rc<Self>, notice: Option<String>) {
        let n = self.next();
        self.commit.set_sensitive(false);
        self.listing.take();
        self.store.remove_all();
        self.refresh.set_sensitive(false);
        self.branch.set_text("Reading repository…");
        self.branch.set_tooltip_text(None);
        self.count.set_text("");
        let history = self.history.active.get();
        self.note(if history {
            "Reading commits…"
        } else {
            "Checking changes…"
        });
        let folder = self.folder.clone();
        let link = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || {
                let snapshot = git::scan(&folder)?;
                let commits = if history {
                    git::history::recent(&snapshot)?
                } else {
                    Vec::new()
                };
                Ok((snapshot, commits))
            })
            .await
            .unwrap_or(Err("Unable to read Git changes."));
            let Some(d) = link.upgrade().filter(|d| d.epoch.get() == n) else {
                return;
            };
            d.refresh.set_sensitive(true);
            match result {
                Ok((snapshot, commits)) => {
                    d.history.commits.replace(commits);
                    if !history {
                        d.commit_state(&snapshot);
                    }
                    let root = git::label(&snapshot.root);
                    let base = root.rsplit('/').next().unwrap_or(&root);
                    d.branch
                        .set_text(&format!("{base}   /   {}", snapshot.branch));
                    d.branch.set_tooltip_text(Some(&root));
                    d.listing.replace(Some(snapshot));
                    d.populate();
                    if let Some(notice) = notice {
                        d.status.set_text(&notice);
                        d.status.set_tooltip_text(Some(&notice));
                    }
                }
                Err(message) => {
                    d.branch.set_text("Unavailable");
                    d.note(message);
                }
            }
        });
    }
    fn populate(self: &Rc<Self>) {
        let listing = self.listing.borrow();
        let Some(data) = listing.as_ref() else { return };
        self.next();
        let needle = self.filter.text().trim().to_lowercase();
        if self.history.active.get() {
            self.filter_commits(&needle);
            return;
        }
        let matches: Vec<_> = data
            .entries
            .iter()
            .filter(|e| {
                needle.is_empty()
                    || e.title().to_lowercase().contains(&needle)
                    || e.group.name().to_lowercase().starts_with(&needle)
            })
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.store.splice(0, self.store.n_items(), &matches);
        self.count.set_text(&format!(
            "{} / {} changes",
            matches.len(),
            data.entries.len()
        ));
        if data.entries.is_empty() {
            self.note("No file changes to review.")
        } else if matches.is_empty() {
            self.note("No matching changes.")
        } else {
            self.note("Select a change to inspect its diff.");
        }
    }
    fn inspect(self: &Rc<Self>, i: u32) {
        let Some(value) = self.store.item(i).and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        if self.history.active.get() {
            if let Ok(commit) = value.try_borrow::<git::history::Commit>() {
                self.inspect_commit(commit.clone());
            }
            return;
        }
        let entry = value.borrow::<git::Entry>().clone();
        let Some((root, branch, head)) = self
            .listing
            .borrow()
            .as_ref()
            .map(|s| (s.root.clone(), s.branch.clone(), s.head.clone()))
        else {
            return;
        };
        let n = self.next();
        self.note("Reading patch…");
        let link = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(100)).await;
            if link.upgrade().is_none_or(|d| d.epoch.get() != n) {
                return;
            }
            let result = gio::spawn_blocking(move || {
                let edit = Edit::prepare(&root, &branch, &head, &entry);
                git::diff(&root, &entry).map(|pair| {
                    let hunks = edit.as_ref().ok().and_then(|e| Hunks::prepare(e, &pair.0));
                    (entry, pair, edit, hunks)
                })
            })
            .await
            .unwrap_or(Err("Unable to prepare this diff."));
            let Some(d) = link.upgrade().filter(|d| d.epoch.get() == n) else {
                return;
            };
            match result {
                Ok((entry, (raw, review), edit, hunks)) => {
                    d.clear();
                    d.status.set_text(&format!(
                        "{}   ·   {}",
                        entry.group.name(),
                        review.summary()
                    ));
                    d.copy.set_sensitive(entry.path.to_str().is_some());
                    d.action.set_text(if entry.group == git::Group::Staged {
                        "UNSTAGE"
                    } else {
                        "STAGE"
                    });
                    d.stage.set_sensitive(edit.is_ok());
                    let tip = match &edit {
                        Ok(edit) if edit.unstaging() => "Unstage the selected file…",
                        Ok(_) => "Stage the selected file…",
                        Err(msg) => {
                            d.status.set_text(msg);
                            d.status.set_tooltip_text(Some(msg));
                            *msg
                        }
                    };
                    d.stage.set_tooltip_text(Some(tip));
                    d.hunks.set_visible(hunks.is_some());
                    d.hunks
                        .set_tooltip_text(Some(if entry.group == git::Group::Staged {
                            "Unstage just one hunk…  ·  Ctrl H"
                        } else {
                            "Stage just one hunk…  ·  Ctrl H"
                        }));
                    d.selected.replace(Some(Selection {
                        path: Some(entry.path),
                        raw,
                        edit: edit.ok(),
                        hunks,
                    }));
                    d.open.set_sensitive(true);
                    d.preview.append(&review.widget(d.comments.clone()));
                }
                Err(msg) => d.note(msg),
            }
        });
    }

    fn confirm(self: &Rc<Self>, parent: &gtk::Window) {
        let selected = self.selected.borrow();
        let Some(edit) = selected.as_ref().and_then(|s| s.edit.as_ref()) else {
            return;
        };
        let window = gtk::Window::builder()
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(480)
            .title("Confirm Git change")
            .build();
        let body = gtk::Box::new(V, 14);
        body.set_margin_start(22);
        body.set_margin_end(22);
        body.set_margin_top(16);
        body.set_margin_bottom(28);
        let caption = if edit.unstaging() { "UNSTAGE" } else { "STAGE" };
        body.append(&ui::label(&format!("GIT   /   {caption} FILE?"), "section"));
        let text = ui::label(&edit.detail(), "catalog-note");
        text.set_wrap(true);
        text.set_width_chars(1);
        text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(205)
                .child(&text)
                .build(),
        );
        let footer = gtk::Box::new(H, 8);
        let cancel = key("CANCEL", press::Style::Key);
        footer.append(&cancel);
        footer.append(&ui::short(""));
        let yes = key(caption, press::Style::Key);
        footer.append(&yes);
        body.append(&footer);
        window.set_child(Some(&press::plate(&body, &body, press::Style::Paper)));
        let weak = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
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
        let epoch = self.epoch.get();
        let link = Rc::downgrade(self);
        let weak = window.downgrade();
        yes.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade()
                && w.is_visible()
            {
                w.close();
                if let Some(d) = link.upgrade().filter(|d| d.epoch.get() == epoch) {
                    d.apply(None);
                }
            }
        });
        window.present();
        cancel.grab_focus();
    }
    fn apply(self: &Rc<Self>, hunk: Option<usize>) {
        let Some(Selection {
            path: Some(path),
            raw,
            edit: Some(edit),
            hunks,
        }) = self.selected.take()
        else {
            return;
        };
        let n = self.next();
        self.commit.set_sensitive(false);
        self.listing.take();
        self.store.remove_all();
        self.refresh.set_sensitive(false);
        self.filter.set_sensitive(false);
        self.note("Checking the selected file and updating the staging area…");
        self.count.set_text("");
        let part = hunk.map_or_else(String::new, |i| format!(" hunk {}", i + 1));
        let notice = format!("{}{part}   ·   {}", edit.result_label(), git::label(&path));
        let link = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || match hunk {
                Some(i) => hunks
                    .ok_or("Hunk unavailable. Refresh to try again.")?
                    .apply(&edit, &raw, i),
                None => edit.apply(&raw),
            })
            .await
            .unwrap_or(Err("Refresh to check the staging area."));
            if let Some(d) = link.upgrade().filter(|d| d.epoch.get() == n) {
                d.filter.set_sensitive(true);
                match result {
                    Ok(()) => d.reload_with(Some(notice)),
                    Err(msg) => {
                        d.refresh.set_sensitive(true);
                        d.note(msg);
                        d.status.set_text("Refresh to review changes");
                    }
                }
            }
        });
    }
}
