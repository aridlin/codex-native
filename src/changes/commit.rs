use super::{
    Dialog, H, V,
    git::{self, commit::Plan},
    key,
};
use crate::{
    press::{self, Style},
    ui,
};
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

impl Dialog {
    fn writable(&self) -> bool {
        self.mode.upgrade().is_some_and(|m| m.selected() == 1)
    }
    pub(super) fn commit_state(&self, snapshot: &git::Snapshot) {
        let issue = if !self.writable() {
            Some("Committing requires Workspace write.")
        } else if self.folder != snapshot.root {
            Some("Open the repository root as the chat folder to commit.")
        } else if snapshot
            .entries
            .iter()
            .any(|e| e.group == git::Group::Conflict)
        {
            Some("Resolve conflicts before committing.")
        } else if snapshot.branch == "(detached)" {
            Some("Check out a branch to commit.")
        } else if !snapshot
            .entries
            .iter()
            .any(|e| e.group == git::Group::Staged)
        {
            Some("Stage a file to commit.")
        } else {
            None
        };
        self.commit.set_sensitive(issue.is_none());
        self.commit.set_tooltip_text(Some(
            issue.unwrap_or("Review all staged changes and commit locally…"),
        ));
    }
    pub(super) fn review_commit(self: &Rc<Self>, parent: &gtk::Window) {
        if !self.writable() || !self.commit.is_sensitive() {
            return;
        }
        let Some((folder, branch, head)) = self
            .listing
            .borrow()
            .as_ref()
            .map(|s| (s.root.clone(), s.branch.clone(), s.head.clone()))
        else {
            return;
        };
        if folder != self.folder {
            return;
        }
        let epoch = self.epoch.get();
        let window = gtk::Window::builder()
            .title("Review staged changes")
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(735)
            .default_height(502)
            .build();
        let body = gtk::Box::new(V, 8);
        body.set_margin_start(18);
        body.set_margin_top(12);
        body.set_margin_end(18);
        body.set_margin_bottom(28);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let headbar = gtk::Box::new(H, 10);
        headbar.append(&ui::label("GIT    /    COMMIT", "section"));
        let target = ui::short(&format!(
            "{}   /   {branch}",
            git::label(folder.file_name().unwrap_or_default().as_ref())
        ));
        target.add_css_class("title");
        target.set_tooltip_text(Some(&format!("{}   /   {branch}", git::label(&folder))));
        headbar.append(&target);
        let summary = ui::label("", "minor");
        headbar.append(&summary);
        body.append(&headbar);
        let pane = gtk::Box::new(V, 0);
        pane.add_css_class("preview");
        pane.set_vexpand(true);
        let loading = ui::label("Reading all staged changes…", "minor");
        loading.set_vexpand(true);
        loading.set_xalign(0.5);
        loading.set_width_chars(1);
        loading.set_wrap(true);
        pane.append(&loading);
        let diff = press::plate(&pane, &pane, Style::Field);
        diff.set_vexpand(true);
        body.append(&diff);

        let controls = gtk::Box::new(V, 6);
        controls.set_visible(false);
        let author = ui::short("");
        author.add_css_class("minor");
        controls.append(&author);
        let editor = gtk::TextView::builder()
            .buffer(&self.message)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(8)
            .right_margin(8)
            .top_margin(5)
            .bottom_margin(5)
            .accepts_tab(false)
            .build();
        editor.add_css_class("prompt");
        editor.update_property(&[gtk::accessible::Property::Label("Commit message")]);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(60)
            .child(&editor)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        let hint = ui::label("Commit message", "minor");
        hint.set_valign(gtk::Align::Start);
        hint.set_margin_start(8);
        hint.set_margin_top(6);
        hint.set_can_target(false);
        overlay.add_overlay(&hint);
        controls.append(&press::plate(&overlay, &editor, Style::Field));
        body.append(&controls);
        let footer = gtk::Box::new(H, 10);
        let cancel = key("CANCEL", Style::Key);
        let note = ui::short("");
        note.add_css_class("minor");
        let commit = key("COMMIT LOCALLY", Style::Primary);
        commit.set_visible(false);
        footer.append(&cancel);
        footer.append(&note);
        footer.append(&commit);
        body.append(&footer);
        let weak = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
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
        window.present();
        cancel.grab_focus();
        let link = Rc::downgrade(self);
        let weak = window.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || Plan::prepare(&folder, &branch, &head))
                .await
                .unwrap_or(Err("Unable to read staged changes."));
            let Some(w) = weak.upgrade().filter(|w| w.is_visible()) else {
                return;
            };
            let Some(d) = link
                .upgrade()
                .filter(|d| d.epoch.get() == epoch && d.writable())
            else {
                w.close();
                return;
            };
            match result {
                Err(text) => {
                    loading.set_text(text);
                    loading.add_css_class("error");
                }
                Ok((plan, review)) => {
                    pane.remove(&loading);
                    summary.set_text(&review.summary());
                    pane.append(&review.widget(d.comments.clone()));
                    let by = if plan.author == plan.committer {
                        format!("Author   {}", plan.author)
                    } else {
                        format!(
                            "Author   {}   /   Committer   {}",
                            plan.author, plan.committer
                        )
                    };
                    author.set_text(&by);
                    author.set_tooltip_text(Some(&by));
                    controls.set_visible(true);
                    commit.set_visible(true);
                    let button = commit.clone();
                    let ready = move |b: &gtk::TextBuffer| {
                        let text = b.text(&b.start_iter(), &b.end_iter(), false);
                        hint.set_visible(b.char_count() == 0);
                        note.set_text(if text.len() > 8192 {
                            "Message exceeds 8 KiB."
                        } else {
                            "All staged changes  ·  No push"
                        });
                        commit.set_sensitive(Plan::valid(&text));
                    };
                    ready(&d.message);
                    let handler = d.message.connect_changed(ready);
                    let buffer = d.message.clone();
                    let handler = RefCell::new(Some(handler));
                    w.connect_hide(move |_| {
                        if let Some(handler) = handler.take() {
                            buffer.disconnect(handler);
                        }
                    });
                    {
                        let plan = RefCell::new(Some(plan));
                        button.connect_clicked(move |_| {
                            if let Some(d) = link
                                .upgrade()
                                .filter(|d| d.epoch.get() == epoch && d.writable())
                                && let Some(window) = weak.upgrade().filter(|w| w.is_visible())
                                && let Some(plan) = plan.take()
                            {
                                let b = &d.message;
                                let text = b.text(&b.start_iter(), &b.end_iter(), false);
                                if Plan::valid(&text) {
                                    window.close();
                                    d.commit_staged(plan, text.to_string());
                                }
                            }
                        });
                    }
                    editor.grab_focus();
                }
            }
        });
    }
    fn commit_staged(self: &Rc<Self>, plan: Plan, text: String) {
        let epoch = self.next();
        self.commit.set_sensitive(false);
        self.listing.take();
        self.store.remove_all();
        self.refresh.set_sensitive(false);
        self.filter.set_sensitive(false);
        self.note("Checking the staged patch and creating a local commit…");
        self.count.set_text("");
        let link = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || plan.commit(&text))
                .await
                .unwrap_or(Err("Check git log and refresh before retrying."));
            if let Some(d) = link.upgrade().filter(|d| d.epoch.get() == epoch) {
                d.filter.set_sensitive(true);
                match result {
                    Ok(notice) => {
                        d.message.set_text("");
                        d.reload_with(Some(notice));
                    }
                    Err(msg) => {
                        d.refresh.set_sensitive(true);
                        d.note(msg);
                        d.status.set_text("Refresh to review again");
                    }
                }
            }
        });
    }
}
