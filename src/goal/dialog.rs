use super::{Action, Goal, Intent, Status, input};
use crate::{
    Event, Sender, emit,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};

pub(super) struct Editor {
    pub window: gtk::Window,
    pub stats: gtk::Label,
    pub actions: gtk::Box,
    note: gtk::Label,
}
impl Editor {
    pub fn stale(&self) {
        self.actions.set_sensitive(false);
        self.note
            .set_text("This goal changed. Close and reopen it to see the latest details.");
        self.note.add_css_class("error");
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.window.close();
    }
}

fn key(name: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(name, "action"), style);
    b
}
fn commit(tx: &Sender, epoch: u64, intent: Intent) {
    emit(tx, Event::Goal(Action::Apply(epoch, intent)));
}

pub(super) fn show(c: &crate::Client, seed: &str) -> Editor {
    let goal = c.active.goal.current.as_ref();
    let tx = &c.active.tx;
    let epoch = c.tasks.navigation;
    let status = goal.map(|g| g.status);
    let active = status == Some(Status::Active);
    let running = c.active.phase != crate::Phase::Idle;
    let editable = !running && !active && status != Some(Status::Complete);
    let window = gtk::Window::builder()
        .transient_for(&c.ui.window)
        .title("Codex goal")
        .modal(true)
        .destroy_with_parent(true)
        .default_width(564)
        .build();
    let body = gtk::Box::new(V, 12);
    body.add_css_class("goal-editor");
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_top(12);
    body.set_margin_bottom(38);
    let top = gtk::Box::new(H, 10);
    top.append(&crate::icons::icon("goal"));
    top.append(&ui::label("CODEX   /   GOAL", "section"));
    let state = ui::short(status.map(Status::label).unwrap_or("NEW"));
    state.add_css_class("section");
    state.set_xalign(1.);
    if matches!(
        status,
        Some(Status::Usage | Status::Blocked | Status::Budget)
    ) {
        state.add_css_class("error");
    }
    top.append(&state);
    let close = crate::icons::button("window-close-symbolic");
    close.set_tooltip_text(Some("Close  ·  Esc"));
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close();
        }
    });
    top.append(&close);
    body.append(&top);

    let inset = gtk::Box::new(V, 7);
    inset.set_margin_start(15);
    inset.set_margin_end(24);
    inset.set_margin_top(12);
    inset.set_margin_bottom(23);
    let row = gtk::Box::new(H, 8);
    row.append(&ui::label("OBJECTIVE", "section"));
    let stats = ui::short(&goal.map(Goal::stats).unwrap_or_default());
    stats.set_xalign(1.);
    stats.add_css_class("minor");
    row.append(&stats);
    inset.append(&row);
    let text = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .editable(editable)
        .cursor_visible(editable)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .build();
    let initial = if editable && !seed.is_empty() {
        seed
    } else {
        goal.map_or("", |g| g.objective.as_str())
    };
    text.buffer().set_text(initial);
    text.buffer().place_cursor(&text.buffer().start_iter());
    let scroll = gtk::ScrolledWindow::builder()
        .child(&text)
        .min_content_height(110)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    scroll.add_css_class("goal-text");
    inset.append(&scroll);
    let budget = gtk::Entry::new();
    budget.set_placeholder_text(Some("No limit"));
    budget.set_input_purpose(gtk::InputPurpose::Digits);
    budget.set_width_chars(17);
    budget.set_max_length(20);
    if let Some(n) = goal.and_then(|g| g.budget) {
        budget.set_text(&n.to_string());
    }
    if editable {
        let limits = gtk::Box::new(H, 10);
        let title = ui::label("Goal token budget", "title");
        title.set_hexpand(true);
        limits.append(&title);
        limits.append(&budget);
        inset.append(&limits);
        let detail = ui::label("A response in progress can exceed the budget.", "minor");
        detail.set_margin_bottom(5);
        inset.append(&detail);
    } else if let Some(g) = goal
        && let Some(n) = g.budget
        && n > 0
    {
        let bar = gtk::ProgressBar::new();
        bar.set_fraction((g.used as f64 / n as f64).min(1.));
        inset.append(&bar);
    }
    body.append(&press::plate(&inset, &text, Style::Panel));

    let note = ui::label(
        if active && !c.active.goal.owned {
            "This goal is saved as active. Resume here to run it with this chat’s settings. Opening the chat alone starts no work."
        } else if active {
            "Codex continues across turns. Pause stops the current turn and saves progress. Your draft stays in the composer."
        } else if running {
            "This turn is still running. Manage the goal after it finishes."
        } else if status == Some(Status::Complete) {
            "This goal is complete. Clear it to start a new one. The conversation and files stay in place."
        } else if goal.is_some() {
            "Resume continues with the tokens already counted. The chat’s usage stopper still applies. Attachments stay in the composer."
        } else {
            "Codex can work across multiple turns while the app is open. The chat’s usage stopper still applies. Attachments stay in the composer."
        },
        "goal-note",
    );
    note.set_wrap(true);
    note.set_max_width_chars(56);
    note.set_lines(4);
    note.set_ellipsize(gtk::pango::EllipsizeMode::End);
    body.append(&note);
    let actions = gtk::Box::new(H, 8);
    if goal.is_some() && !active && !running {
        let remove = key("CLEAR", Style::Danger);
        let t = tx.clone();
        let info = note.clone();
        let armed = std::cell::Cell::new(false);
        remove.connect_clicked(move|b|{
            if armed.replace(true){ commit(&t,epoch,Intent::Clear);return; }
            press::key(b,&ui::label("CLEAR GOAL?","action"),Style::Danger);
            info.set_text("Click again to remove this objective and its counters. Chat messages and files will remain.");
            info.add_css_class("error");
        });
        actions.append(&remove);
    }
    let space = gtk::Box::new(H, 0);
    space.set_hexpand(true);
    actions.append(&space);
    if active {
        let button = key("PAUSE", Style::Key);
        let t = tx.clone();
        button.connect_clicked(move |_| commit(&t, epoch, Intent::Pause));
        actions.append(&button);
        if !c.active.goal.owned && !running {
            let resume = key("RESUME HERE", Style::Primary);
            let t = tx.clone();
            resume.connect_clicked(move |_| commit(&t, epoch, Intent::Continue));
            actions.append(&resume);
        }
    }
    if editable {
        for (start, label, style) in [
            (false, "SAVE PAUSED", Style::Key),
            (
                true,
                if goal.is_some() {
                    "RESUME"
                } else {
                    "START GOAL"
                },
                Style::Primary,
            ),
        ] {
            let b = key(label, style);
            let (field, cap, t, info) = (text.clone(), budget.clone(), tx.clone(), note.clone());
            let used = goal.map_or(0, |g| g.used);
            b.connect_clicked(move |_| {
                match input(&ui::content(&field), &cap.text(), used, start) {
                    Ok(intent) => commit(&t, epoch, intent),
                    Err(message) => {
                        info.set_text(message);
                        info.add_css_class("error");
                    }
                }
            });
            actions.append(&b);
        }
    }
    body.append(&actions);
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
    window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    if editable {
        text.grab_focus();
    } else {
        close.grab_focus();
    }
    window.present();
    Editor {
        window,
        stats,
        actions,
        note,
    }
}
