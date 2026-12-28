//! Launch a chat in a separate checkout. The source page keeps its thread,
//! draft and any running turn. Creating a branch never sends a message.
use super::{
    git::{
        self,
        worktrees::{self as backend, Entry, Overview},
    },
    key,
};
use crate::{
    Client, Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

pub struct Target {
    login: u64,
    navigation: u64,
    source: PathBuf,
    path: PathBuf,
}
struct Panel {
    window: glib::WeakRef<gtk::Window>,
    tx: Sender,
    login: u64,
    navigation: u64,
    folder: PathBuf,
    writable: glib::WeakRef<gtk::DropDown>,
    current: gtk::Label,
    note: gtk::Label,
    list: gtk::Box,
    refresh: gtk::Button,
    create: gtk::Button,
    branch: gtk::Entry,
    path: gtk::Entry,

    group: gtk::Box,
    data: RefCell<Option<Overview>>,
    busy: Cell<bool>,
    edited: Cell<bool>,
    new_chat: bool,
}

fn path_label(path: &Path, current: &Path) -> String {
    if let Some(parent) = current.parent()
        && let Ok(relative) = path.strip_prefix(parent)
        && relative.components().count() == 1
    {
        return format!("../{}", git::label(relative));
    }
    git::label(path)
}
fn short(head: &str) -> &str {
    head.get(..8).unwrap_or("No commits")
}
fn branch_label(entry: &Entry) -> String {
    if entry.bare {
        return "Bare repository".into();
    }
    entry
        .branch
        .as_ref()
        .map(|b| git::label(Path::new(b)))
        .unwrap_or_else(|| "Detached HEAD".into())
}
fn suggested(current: &Path, branch: &str) -> Option<PathBuf> {
    let branch = branch.trim();
    if branch.is_empty() {
        return None;
    }
    let suffix = branch.replace('/', "-");
    let name = current.file_name()?.to_str()?;
    Some(current.with_file_name(format!("{name}-{suffix}")))
}

impl Client {
    pub fn use_worktree(&mut self, t: Target) {
        if !self.foreground
            || self.web.active
            || self.tasks.navigation != t.navigation
            || self.login != t.login
            || Path::new(&self.active.path) != t.source
        {
            return;
        }
        if !self.can_navigate() || self.ui.attachments.pending() {
            self.ui.message(
                "Wait for the current operation before switching folders.",
                true,
            );
            return;
        }
        let Some(path) = t.path.to_str().filter(|s| !s.chars().any(char::is_control)) else {
            self.ui.message(
                "This folder name cannot be displayed. Choose a different worktree.",
                true,
            );
            return;
        };
        if !t.path.is_dir() || t.path.canonicalize().ok().as_ref() != Some(&t.path) {
            self.ui
                .message("The folder changed. Reopen Worktrees.", true);
            return;
        }
        if self.active.id.is_some() {
            if self.drafts.new_chat_occupied(self.active.tx.page) {
                self.ui.message("New chat already has a draft or project. Send or clear it before opening a worktree.",true);
                return;
            }
            self.navigate(None);
            if self.active.id.is_some() || self.web.active {
                return;
            }
        }
        self.ui.preview.leave_workspace();
        self.active.automatic = false;
        self.active.path = path.into();
        self.ui.project(path);
        self.ui.prompt.grab_focus();
        self.ui.message(
            "Worktree selected. Check access and send when ready.",
            false,
        );
    }

    pub fn open_worktrees(&self) {
        if !self.foreground || self.web.active {
            return;
        }
        let folder = PathBuf::from(&self.active.path);
        if !folder.is_absolute() {
            self.ui.message("Choose a Git project first.", false);
            return;
        }
        let state = &self.active.git_changes;
        if let Some(w) = state.0.upgrade().filter(|w| w.is_visible()) {
            w.present();
            return;
        }
        let window = gtk::Window::builder()
            .title("Git worktrees")
            .modal(true)
            .transient_for(&self.ui.window)
            .destroy_with_parent(true)
            .default_width(702)
            .default_height(466)
            .build();
        state.0.set(Some(&window));
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(22);
        body.set_margin_top(15);
        body.set_margin_bottom(24);
        let top = gtk::Box::new(H, 10);
        top.append(&ui::label("GIT    /    WORKTREES", "section"));
        let current = ui::short("");
        current.add_css_class("title");
        top.append(&current);
        let refresh = icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh worktrees  ·  F5"));
        top.append(&refresh);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        top.append(&close);
        body.append(&top);
        let list = gtk::Box::new(V, 5);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .margin_start(9)
            .margin_end(17)
            .margin_top(11)
            .margin_bottom(14)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let card = press::plate(&scroll, &list, Style::Panel);
        card.set_vexpand(true);
        body.append(&card);
        let group = gtk::Box::new(V, 7);
        let form = gtk::Box::new(H, 8);
        let branch = gtk::Entry::builder()
            .placeholder_text("New branch, e.g. codex/grid")
            .hexpand(true)
            .build();
        branch.set_width_chars(16);
        branch.set_tooltip_text(Some("New local branch  ·  Ctrl N"));
        let create = key("CREATE…", Style::Primary);
        form.append(&ui::label("NEW BRANCH", "section"));
        let branch_plate = press::plate(&branch, &branch, Style::Field);
        branch_plate.set_hexpand(true);
        form.append(&branch_plate);
        form.append(&create);
        group.append(&form);
        let location = gtk::Box::new(H, 8);
        let path = gtk::Entry::builder()
            .placeholder_text("New folder alongside this checkout")
            .hexpand(true)
            .build();
        path.set_width_chars(8);
        path.set_tooltip_text(Some(
            "Absolute path to a new folder. The parent must exist.",
        ));
        let choose = icons::button("folder-symbolic");
        choose.set_tooltip_text(Some("Choose a parent folder for the new worktree"));
        let reset = icons::button("edit-undo-symbolic");
        reset.set_tooltip_text(Some("Use the suggested folder"));
        location.append(&ui::label("FOLDER", "minor"));
        let path_plate = press::plate(&path, &path, Style::Field);
        path_plate.set_hexpand(true);
        location.append(&path_plate);
        location.append(&choose);
        location.append(&reset);
        group.append(&location);
        body.append(&group);
        let note = ui::label("Reading worktrees…", "minor");
        note.set_width_chars(1);
        note.set_wrap(true);
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let p = Rc::new(Panel {
            window: window.downgrade(),
            tx: self.active.tx.clone(),
            login: self.login,
            navigation: self.tasks.navigation,
            folder,
            writable: self.ui.mode.downgrade(),
            current,
            note,
            list,
            refresh,
            create,
            branch,
            path,
            group,
            data: Default::default(),
            busy: Cell::new(false),
            edited: Cell::new(false),
            new_chat: self.active.id.is_none(),
        });
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        let weak = Rc::downgrade(&p);
        p.refresh.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.reload(None)
            }
        });
        let weak = Rc::downgrade(&p);
        p.branch.connect_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.suggest()
            }
        });
        let weak = Rc::downgrade(&p);
        p.path.connect_changed(move |_| {
            if let Some(p) = weak.upgrade() {
                p.edited.set(true);
                p.check()
            }
        });
        let weak = Rc::downgrade(&p);
        reset.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.edited.set(false);
                p.suggest()
            }
        });
        let weak = Rc::downgrade(&p);
        choose.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.choose()
            }
        });
        let weak = Rc::downgrade(&p);
        p.create.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                p.review()
            }
        });
        for e in [&p.path, &p.branch] {
            let weak = Rc::downgrade(&p);
            e.connect_activate(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.review()
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&p);
        keys.connect_key_pressed(move |_, k, _, state| {
            let Some(p) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match k {
                gdk::Key::Escape => {
                    if let Some(w) = p.window.upgrade() {
                        w.close()
                    }
                }
                gdk::Key::F5 => p.reload(None),
                gdk::Key::n if state.contains(gdk::ModifierType::CONTROL_MASK) => {
                    p.branch.grab_focus();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        window.present();
        p.reload(None);
        window.connect_hide(move |_| {
            p.data.take();
        });
    }
}

impl Panel {
    fn visible(&self) -> bool {
        self.window.upgrade().is_some_and(|w| w.is_visible())
    }
    fn can_write(&self) -> bool {
        self.writable.upgrade().is_some_and(|m| m.selected() == 1)
    }
    fn check(&self) {
        self.create
            .set_sensitive(!self.branch.text().trim().is_empty() && !self.path.text().is_empty());
    }
    fn suggest(&self) {
        if !self.edited.get() {
            let dest = self
                .data
                .borrow()
                .as_ref()
                .and_then(|v| suggested(&v.current, &self.branch.text()));
            self.path
                .set_text(dest.as_deref().and_then(Path::to_str).unwrap_or(""));
            self.path.set_position(-1);
            self.edited.set(false);
        }
        self.check();
    }
    fn choose(self: &Rc<Self>) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title("Choose a parent folder")
            .accept_label("Use folder")
            .build();
        let link = Rc::downgrade(self);
        dialog.select_folder(Some(&w), gio::Cancellable::NONE, move |r| {
            let Some(p) = link.upgrade().filter(|p| p.visible() && !p.busy.get()) else {
                return;
            };
            let Ok(file) = r else { return };
            let Some(parent) = file.path() else {
                p.note.set_text("Choose a local parent folder.");
                return;
            };
            let current = PathBuf::from(p.path.text().as_str());
            let next = parent.join(
                current
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("new-worktree")),
            );
            if let Some(text) = next.to_str() {
                p.path.set_text(text);
                p.path.set_position(-1);
                p.edited.set(true);
            }
        });
    }
    fn wait(&self, busy: bool) {
        self.busy.set(busy);
        self.list.set_sensitive(!busy);
        self.refresh.set_sensitive(!busy);
        self.group.set_sensitive(
            !busy
                && self.can_write()
                && self
                    .data
                    .borrow()
                    .as_ref()
                    .is_some_and(|v| !v.head.is_empty()),
        );
    }
    fn note(&self, s: &str) {
        self.note.set_label(s);
        self.note.set_tooltip_text(Some(s));
    }
    fn reload(self: &Rc<Self>, created: Option<PathBuf>) {
        if self.busy.get() {
            return;
        }
        self.wait(true);
        self.note("Reading worktrees…");
        let folder = self.folder.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || backend::list(&folder))
                .await
                .unwrap_or(Err("Could not read the worktrees."));
            let Some(p) = weak.upgrade().filter(|p| p.visible()) else {
                return;
            };
            p.data.take();
            while let Some(row) = p.list.first_child() {
                p.list.remove(&row)
            }
            match result {
                Err(e) => {
                    p.current.set_text("");
                    p.note(e);
                }
                Ok(mut view) => {
                    let branch = view
                        .branch
                        .as_deref()
                        .map(|b| git::label(Path::new(b)))
                        .unwrap_or_else(|| "Detached HEAD".into());
                    p.current
                        .set_text(&format!("{branch}   ·   {}", short(&view.head)));
                    p.current.set_tooltip_text(Some(&git::label(&view.current)));
                    view.entries.sort_by_key(|e| {
                        (created.as_ref() != Some(&e.path), view.current != e.path)
                    });
                    for (n, item) in view.entries.iter().enumerate() {
                        p.row(n, item, &view.current, created.as_ref() == Some(&item.path));
                    }
                    p.note(if created.is_some() {
                        "Created a separate checkout. Select its row to use it."
                    } else if !p.can_write() {
                        "Creation requires Workspace write."
                    } else if view.head.is_empty() {
                        "Make your first commit before creating a worktree."
                    } else {
                        "Starts at HEAD. Your local edits stay here."
                    });
                    p.data.replace(Some(view));
                }
            }
            p.wait(false);
            p.suggest();
        });
    }
    fn row(self: &Rc<Self>, n: usize, e: &Entry, current: &Path, created: bool) {
        let line = gtk::Box::new(H, 6);
        let b = gtk::Button::new();
        let detail = gtk::Box::new(V, 3);
        detail.set_margin_start(10);
        detail.set_margin_end(16);
        detail.set_margin_top(7);
        detail.set_margin_bottom(7);
        let head = gtk::Box::new(H, 8);
        let name = ui::short(&branch_label(e));
        name.add_css_class("title");
        head.append(&name);
        let tag = if e.bare {
            "BARE"
        } else if e.prunable {
            "MISSING"
        } else if created {
            "NEW"
        } else if e.path == current {
            "CURRENT"
        } else if e.locked {
            "LOCKED"
        } else {
            short(&e.head)
        };
        head.append(&ui::label(tag, "section"));
        detail.append(&head);
        let path = ui::short(&path_label(&e.path, current));
        path.add_css_class("minor");
        path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        detail.append(&path);
        b.set_hexpand(true);
        let usable = !e.bare && !e.prunable && e.path.to_str().is_some();
        let tip = git::label(&e.path);
        b.set_tooltip_text(Some(&tip));
        b.set_sensitive(usable);
        press::key(&b, &detail, Style::Field);
        let weak = Rc::downgrade(self);
        b.connect_clicked(move |b| {
            if b.is_mapped()
                && let Some(p) = weak.upgrade()
            {
                p.open(n)
            }
        });
        line.append(&b);
        let copy = icons::button("edit-copy-symbolic");
        copy.set_tooltip_text(Some("Copy worktree path"));
        if let Some(raw) = e.path.to_str().filter(|s| !s.chars().any(char::is_control)) {
            let raw = raw.to_owned();
            let weak = Rc::downgrade(self);
            copy.connect_clicked(move |b| {
                b.clipboard().set_text(&raw);
                if let Some(p) = weak.upgrade() {
                    p.note("Copied worktree path.")
                }
            });
        } else {
            copy.set_sensitive(false)
        }
        line.append(&copy);
        let open = key(
            if self.new_chat {
                "USE FOLDER"
            } else {
                "NEW CHAT"
            },
            if created { Style::Primary } else { Style::Key },
        );
        open.set_valign(gtk::Align::Center);
        open.set_sensitive(usable);
        let weak = Rc::downgrade(self);
        open.connect_clicked(move |b| {
            if b.is_mapped()
                && let Some(p) = weak.upgrade()
            {
                p.open(n)
            }
        });
        line.append(&open);
        self.list.append(&line);
    }
    fn open(self: &Rc<Self>, n: usize) {
        if self.busy.get() {
            return;
        }
        let Some(view) = self.data.borrow().clone() else {
            return;
        };
        let Some(row) = view.entries.get(n).cloned() else {
            return;
        };
        self.wait(true);
        self.note("Checking worktree…");
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || backend::resolve(&view, &row))
                .await
                .unwrap_or(Err("Could not check the selected folder."));
            let Some(p) = weak.upgrade().filter(|p| p.visible()) else {
                return;
            };
            p.wait(false);
            match result {
                Err(e) => p.note(e),
                Ok(path) => {
                    if let Some(w) = p.window.upgrade() {
                        w.close();
                    }
                    emit(
                        &p.tx,
                        Event::UseWorktree(Target {
                            login: p.login,
                            navigation: p.navigation,
                            source: p.folder.clone(),
                            path,
                        }),
                    );
                }
            }
        });
    }
    fn review(self: &Rc<Self>) {
        if self.busy.get() || !self.can_write() || !self.create.is_sensitive() {
            return;
        }
        let Some(view) = self.data.borrow().clone() else {
            return;
        };
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let branch = self.branch.text().trim().to_owned();
        let path = PathBuf::from(self.path.text().as_str());
        if !path.is_absolute()
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control) || git::label(&path) != s)
        {
            self.note("Use an absolute path for the new folder.");
            return;
        }
        let info = format!(
            "Create branch {} at {} in a new folder?\n\n{}\n\nOnly committed files are checked out. Your current branch and edits stay in place.",
            git::label(Path::new(&branch)),
            short(&view.head),
            git::label(&path)
        );
        let weak = Rc::downgrade(self);
        gtk::AlertDialog::builder()
            .message("Create Git worktree?")
            .detail(info)
            .buttons(["Cancel", "Create worktree"])
            .default_button(0)
            .cancel_button(0)
            .build()
            .choose(Some(&w), gio::Cancellable::NONE, move |r| {
                if !matches!(r, Ok(1)) {
                    return;
                }
                let Some(p) = weak
                    .upgrade()
                    .filter(|p| p.visible() && p.can_write() && !p.busy.get())
                else {
                    return;
                };
                p.wait(true);
                p.note("Creating a separate checkout…");
                let src = p.folder.clone();
                glib::MainContext::default().spawn_local(async move {
                    let result =
                        gio::spawn_blocking(move || backend::create(&src, &view, &path, &branch))
                            .await
                            .unwrap_or(Err("Creation interrupted. Check Git before retrying."));
                    let Some(p) = weak.upgrade().filter(|p| p.visible()) else {
                        return;
                    };
                    p.wait(false);
                    match result {
                        Err(e) => p.note(e),
                        Ok(path) => {
                            p.edited.set(false);
                            p.branch.set_text("");
                            p.reload(Some(path));
                        }
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggests_new_siblings_for_branch_names() {
        let src = Path::new("/work/photo");
        let dest = suggested(src, "codex/fix").unwrap();
        assert_eq!(dest, Path::new("/work/photo-codex-fix"));
        assert_eq!(path_label(&dest, src), "../photo-codex-fix");
        assert_eq!(path_label(Path::new("/mnt/checkout"), src), "/mnt/checkout");
        assert!(suggested(src, " ").is_none());
    }
}
