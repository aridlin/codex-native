use super::{Action, Catalog, Skill};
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

pub(super) struct Dialog {
    pub window: gtk::Window,
    pub id: u64,
    tx: Sender,
    search: gtk::Entry,
    enabled: gtk::ToggleButton,
    disabled: gtk::ToggleButton,
    count: gtk::Label,
    list: gtk::Box,
    details: gtk::Box,
    buttons: gtk::Box,
    left: gtk::ScrolledWindow,
    right: gtk::ScrolledWindow,
    note: gtk::Label,
    refresh: gtk::Button,
    tabs: gtk::Box,
}
impl Drop for Dialog {
    fn drop(&mut self) {
        if self.window.is_visible() {
            self.window.close();
        }
    }
}

fn lines(text: &str, class: &str) -> gtk::Label {
    let l = ui::label(text, class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_width_chars(1);
    l.set_hexpand(true);
    l.set_selectable(true);
    l
}
fn clear(b: &gtk::Box) {
    while let Some(w) = b.first_child() {
        b.remove(&w)
    }
}
fn scroller(b: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(b)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}
fn on(b: &gtk::Button, tx: &Sender, a: Action) {
    let t = tx.clone();
    b.connect_clicked(move |_| emit(&t, Event::Skills(a)));
}
fn shown(path: &str) -> String {
    std::path::Path::new(path)
        .strip_prefix(glib::home_dir())
        .map_or_else(|_| path.to_string(), |p| format!("~/{}", p.display()))
}
impl Dialog {
    pub fn new(c: &Client, id: u64) -> Self {
        let tx = c.active.tx.clone();
        let window = gtk::Window::builder()
            .title("Codex skills")
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(724)
            .default_height(472)
            .build();
        window.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(30);
        let head = gtk::Box::new(H, 10);
        head.append(&ui::label("SKILLS   /", "section"));
        let root = &c.active.path;
        let scope = ui::short(&if root.is_empty() {
            "No project".to_string()
        } else {
            shown(root)
        });
        scope.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        scope.set_tooltip_text(Some(if root.is_empty() {
            "User, plugin and system skills"
        } else {
            root
        }));
        head.append(&scope);
        let count = ui::label("", "minor");
        head.append(&count);
        let refresh = icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh skills  ·  F5"));
        on(&refresh, &tx, Action::Refresh(id));
        head.append(&refresh);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);

        let tabs = gtk::Box::new(H, 6);
        let search = gtk::Entry::builder()
            .placeholder_text("Search skills, paths or descriptions")
            .hexpand(true)
            .max_length(256)
            .build();
        search.add_css_class("task-search");
        let t = tx.clone();
        search.connect_changed(move |_| emit(&t, Event::Skills(Action::Filter(id))));
        tabs.append(&search);
        let all = gtk::ToggleButton::with_label("All");
        let enabled = gtk::ToggleButton::with_label("Enabled");
        let disabled = gtk::ToggleButton::with_label("Disabled");
        enabled.set_group(Some(&all));
        disabled.set_group(Some(&all));
        all.set_active(true);
        for b in [&all, &enabled, &disabled] {
            b.add_css_class("task-filter");
            let t = tx.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    emit(&t, Event::Skills(Action::Filter(id)))
                }
            });
            tabs.append(b);
        }
        body.append(&tabs);
        let panes = gtk::Box::new(H, 10);
        panes.set_vexpand(true);
        let list = gtk::Box::new(V, 3);
        let left = scroller(&list);
        left.set_hexpand(false);
        left.set_width_request(249);
        panes.append(&left);
        let info = gtk::Box::new(V, 8);
        info.set_margin_start(14);
        info.set_margin_end(20);
        info.set_margin_top(12);
        info.set_margin_bottom(18);
        let details = gtk::Box::new(V, 9);
        let right = scroller(&details);
        info.append(&right);
        let buttons = gtk::Box::new(H, 8);
        buttons.set_halign(gtk::Align::End);
        info.append(&buttons);
        let panel = press::plate(&info, &details, Style::Panel);
        panel.set_hexpand(true);
        panel.set_vexpand(true);
        panes.append(&panel);
        body.append(&panes);
        let note = ui::short("");
        note.add_css_class("minor");
        note.add_css_class("catalog-note");
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = window.downgrade();
        let find = search.downgrade();
        let t = tx.clone();
        keys.connect_key_pressed(move |_, k, _, mods| {
            match k {
                gdk::Key::Escape => {
                    if let Some(w) = w.upgrade() {
                        w.close()
                    }
                }
                gdk::Key::F5 => emit(&t, Event::Skills(Action::Refresh(id))),
                gdk::Key::f if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                    if let Some(e) = find.upgrade() {
                        e.grab_focus();
                        e.select_region(0, -1)
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        let t = tx.clone();
        window.connect_close_request(move |_| {
            emit(&t, Event::Skills(Action::Close(id)));
            glib::Propagation::Proceed
        });
        window.present();
        search.grab_focus();
        Self {
            window,
            id,
            tx,
            search,
            enabled,
            disabled,
            count,
            list,
            details,
            buttons,
            left,
            right,
            note,
            refresh,
            tabs,
        }
    }
    fn note(&self, text: &str) {
        self.note.set_text(text);
        self.note.set_tooltip_text(Some(text));
    }
    pub fn busy(&self, status: &str) {
        self.buttons.set_sensitive(false);
        self.list.set_sensitive(false);
        self.refresh.set_sensitive(false);
        self.note(status);
    }
    fn button(&self, label: &str, style: Style, a: Action) {
        let b = gtk::Button::new();
        press::key(&b, &ui::label(label, "action"), style);
        on(&b, &self.tx, a);
        self.buttons.append(&b);
    }
    fn skill(&self, s: &Skill, serial: u64, i: usize, confirm: bool) {
        let mode = if s.enabled { "Disable" } else { "Enable" };
        if confirm {
            self.details
                .append(&lines(&format!("{mode} this skill?"), "section"));
            self.details.append(&lines(&s.name, "title"));
            self.details.append(&lines(
                "This changes the setting for this exact path in your shared Codex profile. \
                It also affects other chats using the skill. Existing draft attachments stay in place.",
                "",
            ));
            self.details.append(&lines(&shown(&s.path), "minor"));
            // A second click where Enable or Disable was must not confirm.
            if s.enabled {
                self.button("Cancel", Style::Key, Action::Toggle(serial, i));
                self.button(mode, Style::Danger, Action::Confirm(serial, i));
            } else {
                self.button(mode, Style::Primary, Action::Confirm(serial, i));
                self.button("Cancel", Style::Key, Action::Toggle(serial, i));
            }
            return;
        }
        let status = gtk::Box::new(H, 8);
        status.append(&ui::label(
            if s.enabled { "ENABLED" } else { "DISABLED" },
            if s.enabled { "section" } else { "muted" },
        ));
        status.append(&ui::label(&format!(" /   {}", s.scope), "minor"));
        self.details.append(&status);
        self.details.append(&lines(&s.name, "title"));
        if !s.description.is_empty() {
            self.details.append(&lines(&s.description, ""));
        }
        if !s.plugin.is_empty() {
            self.details
                .append(&lines(&format!("Plugin  ·  {}", s.plugin), "minor"));
        }
        if s.dependencies > 0 {
            self.details.append(&lines(
                &format!("Tool dependencies  ·  {}", s.dependencies),
                "minor",
            ));
        }
        self.details.append(&ui::label("SOURCE", "section"));
        self.details.append(&lines(&shown(&s.path), "minor"));
        if s.blocked {
            self.details.append(&lines(
                "The parent plugin is disabled or unavailable.",
                "error",
            ));
        } else {
            self.button(&format!("{mode}…"), Style::Key, Action::Toggle(serial, i));
            if s.enabled {
                self.button("Attach skill", Style::Primary, Action::Attach(serial, i));
            }
        }
    }

    pub fn render(
        &self,
        catalog: &Catalog,
        serial: u64,
        selected: Option<usize>,
        confirm: bool,
        notice: &str,
    ) -> Option<usize> {
        self.refresh.set_sensitive(!confirm);
        self.tabs.set_sensitive(!confirm);
        self.buttons.set_sensitive(true);
        self.list.set_sensitive(!confirm);
        clear(&self.details);
        clear(&self.buttons);
        clear(&self.list);
        let q = self.search.text().trim().to_lowercase();
        let tab = if self.enabled.is_active() {
            1
        } else if self.disabled.is_active() {
            2
        } else {
            0
        };
        let mut hits: Vec<_> = catalog
            .skills
            .iter()
            .enumerate()
            .filter(|(_, s)| s.matches(&q, tab))
            .collect();
        if !q.is_empty() {
            hits.sort_by_cached_key(|(_, s)| {
                let name = s.name.to_lowercase();
                (name != q, !name.starts_with(&q), !name.contains(&q))
            });
        }
        let index = selected
            .and_then(|i| hits.iter().position(|(j, _)| i == *j))
            .unwrap_or(0);
        let active = hits.get(index).map(|(i, _)| *i);
        self.count
            .set_text(&format!("{} / {}", hits.len(), catalog.skills.len()));
        // Mount one chunk of controls, keeping filtering available across all rows.
        let start = index / 64 * 64;
        if start > 0 {
            let b = gtk::Button::with_label("Earlier skills");
            on(&b, &self.tx, Action::Select(serial, hits[start - 64].0));
            self.list.append(&b);
        }
        for &(i, s) in hits.iter().skip(start).take(64) {
            let b = gtk::Button::new();
            b.add_css_class("tool-group");
            if Some(i) == active {
                b.add_css_class("picked");
            }
            let lines = gtk::Box::new(V, 3);
            let name = ui::short(&s.name);
            name.add_css_class("title");
            lines.append(&name);
            let kind = if !s.plugin.is_empty() {
                "Plugin"
            } else {
                s.scope
            };
            lines.append(&ui::label(
                &format!(
                    "{}   ·   {kind}",
                    if s.blocked {
                        "Unavailable"
                    } else if s.enabled {
                        "Enabled"
                    } else {
                        "Disabled"
                    }
                ),
                "minor",
            ));
            b.set_child(Some(&lines));
            b.set_tooltip_text(Some(&shown(&s.path)));
            on(&b, &self.tx, Action::Select(serial, i));
            self.list.append(&b);
        }
        if let Some((i, _)) = hits.get(start + 64) {
            let b = gtk::Button::with_label("More skills");
            on(&b, &self.tx, Action::Select(serial, *i));
            self.list.append(&b);
        }
        if let Some(i) = active {
            self.skill(&catalog.skills[i], serial, i, confirm);
        } else {
            self.details.append(&lines(
                if catalog.skills.is_empty() {
                    "No skills listed."
                } else {
                    "No matching skills. Try another filter."
                },
                "minor",
            ));
        }
        if selected.is_none() || index == start {
            self.left.vadjustment().set_value(0.);
        }
        self.right.vadjustment().set_value(0.);
        if !notice.is_empty() {
            self.note(notice)
        } else if catalog.skipped > 0 {
            self.note(&format!(
                "{} skipped or reported errors  ·  F5 to refresh",
                catalog.skipped
            ))
        } else {
            self.note("Ctrl F  Search    ·    F5  Refresh    ·    Esc  Close");
        }
        active
    }
}
