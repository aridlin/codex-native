use super::{Attention, Run, State, elapsed};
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
use std::rc::Weak;

pub(super) struct Panel {
    pub window: gtk::Window,
    state: gtk::Label,
    time: gtk::Label,
    summary: gtk::Label,
    steps: gtk::Box,
    events: gtk::Box,
    back: gtk::Button,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

impl Panel {
    pub fn new(
        parent: &gtk::ApplicationWindow,
        title: &str,
        tx: &Sender,
        owner: Weak<State>,
    ) -> Self {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .modal(true)
            .destroy_with_parent(true)
            .title("Turn progress")
            .default_width(630)
            .default_height(440)
            .build();
        let body = gtk::Box::new(V, 9);
        body.add_css_class("turn-progress");
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(28);
        let head = gtk::Box::new(H, 12);
        head.append(&ui::label("TURN PROGRESS    /", "section"));
        let name = ui::short(title);
        name.add_css_class("title");
        head.append(&name);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
        head.append(&close);
        body.append(&head);

        let overview = gtk::Box::new(H, 12);
        overview.add_css_class("turn-summary");
        let state = ui::label("", "section");
        state.set_hexpand(true);
        let time = ui::label("", "title");
        overview.append(&state);
        overview.append(&time);
        body.append(&press::plate(&overview, &overview, Style::Field));

        let rows = gtk::Box::new(V, 9);
        rows.set_margin_start(6);
        rows.set_margin_end(12);
        rows.set_margin_bottom(10);
        let summary = ui::label("", "section");
        rows.append(&summary);
        let steps = gtk::Box::new(V, 5);
        rows.append(&steps);
        let recent = ui::label("RECENT ACTIVITY", "section");
        recent.set_margin_top(6);
        rows.append(&recent);
        let events = gtk::Box::new(V, 3);
        rows.append(&events);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        body.append(&scroll);
        let foot = gtk::Box::new(H, 12);
        let hint = ui::short("Latest turn in this window  ·  Newest activity first");
        hint.add_css_class("minor");
        foot.append(&hint);
        let back = gtk::Button::new();
        back.add_css_class("turn-return");
        let weak = window.downgrade();
        let tx = tx.clone();
        let status = owner.clone();
        back.connect_clicked(move |_| {
            let question = status
                .upgrade()
                .is_some_and(|s| s.attention.get().questions > 0);
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            if question {
                emit(&tx, Event::FocusAnswer);
            }
        });
        foot.append(&back);
        body.append(&foot);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, k, _, mods| {
            if matches!(k, gdk::Key::Escape | gdk::Key::F4)
                && !mods.contains(gdk::ModifierType::ALT_MASK)
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        window.connect_close_request(move |_| {
            if let Some(s) = owner.upgrade() {
                s.panel.take();
            }
            glib::Propagation::Stop
        });
        Self {
            window,
            state,
            time,
            summary,
            steps,
            events,
            back,
        }
    }

    pub fn update(
        &self,
        run: &Run,
        attention: Attention,
        time: &str,
        changed: bool,
        events_changed: bool,
    ) {
        self.time.set_text(time);
        let (status, action) = if let Some((_, status)) = run.ended {
            (status, "Back to chat")
        } else if attention.stopping {
            ("STOPPING", "Back to chat")
        } else if attention.questions > 0 {
            ("QUESTION WAITING", "View question")
        } else if attention.reviews > 0 {
            ("PERMISSION REQUESTED", "View request")
        } else {
            ("RUNNING", "Back to chat")
        };
        if self.state.text() != status {
            self.state.set_text(status);
            if status == "FAILED" {
                self.state.add_css_class("error");
            } else {
                self.state.remove_css_class("error");
            }
            self.back.set_label(action);
        }
        if changed {
            self.update_plan(run);
        }
        if changed || events_changed {
            self.update_events(run);
        }
    }

    fn update_plan(&self, run: &Run) {
        let count = run.steps.count();
        self.summary.set_visible(count > 0);
        self.steps.set_visible(count > 0);
        if count > 0 {
            let label = if run.ended.is_some() {
                "LAST REPORTED PLAN"
            } else {
                "PLAN"
            };
            self.summary.set_text(&format!(
                "{label}    /    {} OF {count} DONE",
                run.steps.done
            ));
            run.steps.render(&self.steps, &run.explanation);
        }
    }

    fn update_events(&self, run: &Run) {
        while let Some(w) = self.events.first_child() {
            self.events.remove(&w);
        }
        for item in &run.recent {
            let row = gtk::Box::new(H, 9);
            row.add_css_class("turn-event");
            let at = ui::label(&elapsed(item.time), "minor");
            at.set_width_chars(6);
            let name = ui::short(&item.label);
            name.set_tooltip_text(Some(&item.label));
            let tag = ui::label(
                item.state,
                match item.state {
                    "FAILED" | "DENIED" | "TIMEOUT" => "error",
                    "RUNNING" | "ALLOWED" => "section",
                    _ => "minor",
                },
            );
            row.append(&at);
            row.append(&name);
            row.append(&tag);
            self.events.append(&row);
        }
        if run.recent.is_empty() {
            self.events
                .append(&ui::label("No tool calls or reviews reported.", "minor"));
        }
    }
}
