use super::{Action, Target, repository};
use crate::{
    Client, Event, Sender, emit, icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};

fn button(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}
fn note(text: &str, class: &str) -> gtk::Label {
    let v = ui::label(text, class);
    v.set_wrap(true);
    v.set_max_width_chars(52);
    v
}
pub(super) fn show(c: &Client, seed: Option<String>) {
    let window = gtk::Window::builder()
        .title("Codex code review")
        .modal(true)
        .destroy_with_parent(true)
        .transient_for(&c.ui.window)
        .default_width(588)
        .build();
    let body = gtk::Box::new(V, 12);
    body.add_css_class("goal-editor");
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_top(14);
    body.set_margin_bottom(36);
    let header = gtk::Box::new(H, 8);
    header.append(&icons::icon("edit-find-symbolic"));
    header.append(&ui::label("CODEX   /   CODE REVIEW", "section"));
    let branch = ui::short("Reading local refs…");
    branch.set_xalign(1.);
    branch.add_css_class("minor");
    header.append(&branch);
    let close = icons::button("window-close-symbolic");
    close.set_tooltip_text(Some("Close  ·  Esc"));
    let w = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    header.append(&close);
    body.append(&header);
    let path = c.active.path.clone();
    let folder = ui::short(&path);
    folder.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    folder.set_tooltip_text(Some(&path));
    body.append(&folder);
    let content = gtk::Box::new(V, 10);
    content.set_margin_start(16);
    content.set_margin_end(22);
    content.set_margin_top(15);
    content.set_margin_bottom(24);
    let tabs = gtk::Box::new(H, 0);
    tabs.add_css_class("switcher");
    tabs.add_css_class("sources");
    let stack = gtk::Stack::new();
    stack.set_vhomogeneous(true);
    stack.set_hhomogeneous(true);
    content.append(&tabs);
    content.append(&stack);
    body.append(&press::plate(&content, &content, Style::Panel));
    body.append(&note(
        "This runs a review in the current chat. Draft text and attachments stay in the composer.",
        "goal-note",
    ));
    if c.active.budget.limit.is_some() {
        body.append(&note(
            "This server may omit review tokens. The local token limit may miss this work.",
            "error",
        ));
    }
    let footer = gtk::Box::new(H, 10);
    let status = ui::short(if c.ui.mode.selected() == 1 {
        "Workspace write"
    } else {
        "Read only"
    });
    status.add_css_class("minor");
    footer.append(&status);
    let cancel = button("CANCEL", Style::Key);
    let w = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    footer.append(&cancel);
    let start = button("START REVIEW", Style::Primary);
    start.set_sensitive(false);
    footer.append(&start);
    body.append(&footer);
    let keys = gtk::EventControllerKey::new();
    let w = window.downgrade();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = w.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    window.present();
    let tx = c.active.tx.clone();
    let epoch = c.tasks.navigation;
    let command = seed.as_ref().map(|_| ui::content(&c.ui.prompt));
    let (send, recv) = futures_channel::oneshot::channel();
    let project = path.clone();
    std::thread::spawn(move || {
        let _ = send.send(repository::read(&project));
    });
    let win = window.downgrade();
    glib::spawn_future_local(async move {
        let repo = recv.await.unwrap_or_default();
        let Some(window) = win.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        let caption = repo.current.as_deref().unwrap_or(if repo.root.is_some() {
            "Detached HEAD"
        } else {
            "No Git metadata"
        });
        branch.set_text(caption);
        branch.set_tooltip_text(Some(caption));
        let changes = gtk::Box::new(V, 6);
        changes.append(&ui::label("UNCOMMITTED CHANGES", "section"));
        changes.append(&note(
            "Review staged, unstaged and untracked files in the working tree.",
            "",
        ));
        if let Some(root) = &repo.root
            && root != &path
        {
            let scope = ui::short(&format!("Repository  ·  {root}"));
            scope.set_tooltip_text(Some(root));
            scope.add_css_class("minor");
            changes.append(&scope);
        }
        let base = menu(
            &repo.bases.iter().map(String::as_str).collect::<Vec<_>>(),
            "Base branch",
        );
        let commit = menu(
            &repo
                .commits
                .iter()
                .map(|(_, title)| title.as_str())
                .collect::<Vec<_>>(),
            "Commit",
        );
        let custom = gtk::Box::new(V, 6);
        custom.append(&ui::label("REVIEW INSTRUCTIONS", "section"));
        let input = gtk::TextView::builder()
            .accepts_tab(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(5)
            .bottom_margin(5)
            .left_margin(6)
            .right_margin(6)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(82)
            .child(&input)
            .build();
        scroll.add_css_class("goal-text");
        custom.append(&scroll);
        let seed = seed.unwrap_or_default();
        input.buffer().set_text(&seed);
        let initial = if !seed.is_empty() || repo.root.is_none() {
            "Custom"
        } else {
            "Changes"
        };
        let mut group = None;
        for (name, page, available, hint) in [
            (
                "Changes",
                changes,
                repo.root.is_some(),
                "Review local edits in a Git repository",
            ),
            (
                "Branch",
                base.0,
                !repo.bases.is_empty(),
                "Compare against another local or remote-tracking branch",
            ),
            (
                "Commit",
                commit.0,
                !repo.commits.is_empty(),
                "Select from the last 100 commits on this branch",
            ),
            ("Custom", custom, true, "Enter review instructions"),
        ] {
            stack.add_named(&page, Some(name));
            let b = gtk::ToggleButton::with_label(name);
            b.set_hexpand(true);
            b.set_sensitive(available);
            b.set_tooltip_text(Some(hint));
            if let Some(g) = &group {
                b.set_group(Some(g));
            } else {
                group = Some(b.clone());
            }
            let deck = stack.clone();
            let text = input.clone();
            let submit = start.downgrade();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    deck.set_visible_child_name(name);
                    if let Some(s) = submit.upgrade() {
                        s.set_sensitive(name != "Custom" || valid_custom(&text.buffer()));
                    }
                    if name == "Custom" {
                        text.grab_focus();
                    }
                }
            });
            tabs.append(&b);
            if name == initial {
                b.set_active(true);
                if name != "Custom" {
                    b.grab_focus();
                }
            }
        }
        let submit = start.downgrade();
        let deck = stack.downgrade();
        input.buffer().connect_changed(move |buf| {
            if let Some(s) = submit.upgrade()
                && deck
                    .upgrade()
                    .is_some_and(|d| d.visible_child_name().as_deref() == Some("Custom"))
            {
                s.set_sensitive(valid_custom(buf));
                s.set_tooltip_text(
                    (buf.char_count() > 8000).then_some("Use up to 8,000 characters"),
                );
            }
        });
        let w = window.downgrade();
        start.connect_clicked(move |b| {
            let Some(w) = w.upgrade() else {
                return;
            };
            let target = match stack.visible_child_name().as_deref() {
                Some("Changes") if repo.root.is_some() => Target::Changes,
                Some("Branch") => match repo.bases.get(base.1.selected() as usize) {
                    Some(v) => Target::Base(v.clone()),
                    None => return,
                },
                Some("Commit") => match repo.commits.get(commit.1.selected() as usize) {
                    Some((id, _)) => Target::Commit(id.clone()),
                    None => return,
                },
                Some("Custom") if valid_custom(&input.buffer()) => {
                    Target::Custom(ui::content(&input).trim().to_owned())
                }
                _ => return,
            };
            b.set_sensitive(false);
            submit_review(&tx, epoch, path.clone(), target, command.clone());
            w.close();
        });
    });
}

fn valid_custom(buf: &gtk::TextBuffer) -> bool {
    buf.char_count() <= 8000
        && !buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .trim()
            .is_empty()
}
fn submit_review(tx: &Sender, epoch: u64, path: String, target: Target, command: Option<String>) {
    emit(
        tx,
        Event::CodeReview(Action::Start {
            epoch,
            path,
            target,
            command,
        }),
    );
}
fn menu(values: &[&str], label: &str) -> (gtk::Box, gtk::DropDown) {
    let page = gtk::Box::new(V, 8);
    page.append(&ui::label(
        if label == "Commit" {
            "REVIEW A COMMIT"
        } else {
            "COMPARE WITH BASE BRANCH"
        },
        "section",
    ));
    let list = ui::searchable_menu(values, label);
    page.append(&press::plate(&list, &list, Style::Field));
    page.append(&note(
        if label == "Commit" {
            "Review only the changes introduced by this commit."
        } else {
            "Compare the current branch with the selected base."
        },
        "minor",
    ));
    (page, list)
}
