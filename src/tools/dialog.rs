use super::{Action, Group, Kind, catalog::Source};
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
    filter: gtk::Entry,
    count: gtk::Label,
    groups: gtk::Box,
    details: gtk::Box,
    left: gtk::ScrolledWindow,
    right: gtk::ScrolledWindow,
    note: gtk::Label,
}
impl Drop for Dialog {
    fn drop(&mut self) {
        if self.window.is_visible() {
            self.window.close()
        }
    }
}
fn clear(b: &gtk::Box) {
    while let Some(w) = b.first_child() {
        b.remove(&w)
    }
}
fn lines(text: &str, class: &str) -> gtk::Label {
    let l = ui::label(text, class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(55);
    l.set_hexpand(true);
    l
}
fn action(tx: &Sender, b: &gtk::Button, a: Action) {
    let t = tx.clone();
    b.connect_clicked(move |_| emit(&t, Event::Tools(a)));
}
fn pane(content: &gtk::Box) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(content)
        .build()
}
impl Dialog {
    pub fn new(c: &Client, id: u64, kind: Kind) -> Self {
        let tx = c.active.tx.clone();
        let window = gtk::Window::builder()
            .title("Codex tools")
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(724)
            .default_height(478)
            .build();
        let body = gtk::Box::new(V, 10);
        body.add_css_class("goal-editor");
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(14);
        body.set_margin_bottom(32);
        let head = gtk::Box::new(H, 10);
        let title = ui::label("CODEX   /   TOOLS", "section");
        title.set_hexpand(true);
        head.append(&title);
        let tabs = gtk::Box::new(H, 0);
        tabs.add_css_class("switcher");
        let resources = gtk::ToggleButton::with_label("Resources");
        let mcp = gtk::ToggleButton::with_label("MCP servers");
        resources.set_group(Some(&mcp));
        let apps = gtk::ToggleButton::with_label("Apps");
        let plugins = gtk::ToggleButton::with_label("Plugins");
        plugins.set_group(Some(&mcp));
        apps.set_group(Some(&mcp));
        for (tab, k) in [
            (&mcp, Kind::Mcp),
            (&resources, Kind::Resources),
            (&plugins, Kind::Plugins),
            (&apps, Kind::Apps),
        ] {
            tabs.append(tab);
            tab.set_active(k == kind);
            let tx = tx.clone();
            tab.connect_toggled(move |b| {
                if b.is_active() {
                    emit(&tx, Event::Tools(Action::Load(id, k)))
                }
            });
        }
        head.append(&tabs);
        let refresh = icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh this list"));
        let t = tx.clone();
        refresh.connect_clicked(move |_| {
            emit(
                &t,
                Event::Tools(Action::Load(
                    id,
                    if resources.is_active() {
                        Kind::Resources
                    } else if apps.is_active() {
                        Kind::Apps
                    } else if plugins.is_active() {
                        Kind::Plugins
                    } else {
                        Kind::Mcp
                    },
                )),
            )
        });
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
        let bar = gtk::Box::new(H, 12);
        let filter = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("Search names and tool descriptions")
            .build();
        let t = tx.clone();
        filter.connect_changed(move |_| emit(&t, Event::Tools(Action::Filter(id))));
        bar.append(&filter);
        let count = ui::label("", "minor");
        bar.append(&count);
        body.append(&bar);
        let panes = gtk::Box::new(H, 10);
        let groups = gtk::Box::new(V, 3);
        let left = pane(&groups);
        left.set_hexpand(false);
        left.set_width_request(195);
        panes.append(&left);
        let details = gtk::Box::new(V, 8);
        let right = pane(&details);
        right.set_hexpand(true);
        right.set_margin_start(14);
        right.set_margin_end(21);
        right.set_margin_top(12);
        right.set_margin_bottom(20);
        let panel = press::plate(&right, &details, Style::Panel);
        panel.set_hexpand(true);
        panes.append(&panel);
        body.append(&panes);
        let note = ui::short("");
        note.add_css_class("minor");
        note.add_css_class("catalog-note");
        body.append(&note);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let w = window.downgrade();
        let search = filter.downgrade();
        keys.connect_key_pressed(move |_, k, _, mods| {
            if k == gdk::Key::Escape
                && let Some(w) = w.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            if k == gdk::Key::f
                && mods.contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(search) = search.upgrade()
            {
                search.grab_focus();
                search.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let t = tx.clone();
        window.connect_close_request(move |_| {
            emit(&t, Event::Tools(Action::Close(id)));
            glib::Propagation::Proceed
        });
        let d = Self {
            window,
            id,
            tx,
            filter,
            count,
            groups,
            details,
            left,
            right,
            note,
        };
        d.busy(kind);
        d.window.present();
        d.filter.grab_focus();
        d
    }
    pub fn message(&self, text: &str) {
        self.note.set_text(text);
        self.note.set_tooltip_text(Some(text));
    }
    pub fn busy(&self, kind: Kind) {
        clear(&self.groups);
        clear(&self.details);
        self.filter.set_text("");
        self.filter
            .set_placeholder_text(Some(if kind == Kind::Plugins {
                "Find a plugin or skill"
            } else if kind == Kind::Resources {
                "Find a resource, URI or template"
            } else {
                "Search names and tool descriptions"
            }));
        self.count.set_text("Loading…");
        self.details.append(&lines(
            if kind == Kind::Mcp {
                "Loading server tools…"
            } else if kind == Kind::Resources {
                "Listing MCP resources and templates…"
            } else if kind == Kind::Plugins {
                "Reading installed plugins and skills…"
            } else {
                "Reading connected apps…"
            },
            "title",
        ));
        self.message("Esc to close");
    }
    pub fn unavailable(&self, kind: Kind) {
        clear(&self.details);
        self.count.set_text("Unavailable");
        self.details.append(&lines(
            if kind == Kind::Apps {
                "Codex could not list installed apps."
            } else if kind == Kind::Plugins {
                "Codex could not list installed plugins."
            } else if kind == Kind::Resources {
                "Codex could not list MCP resources."
            } else {
                "Codex could not list MCP servers."
            },
            "error",
        ));
        self.message("Check your account and Codex version, then refresh.");
    }
    pub fn render(
        &self,
        groups: &[Group],
        serial: u64,
        kind: Kind,
        selected: Option<usize>,
        partial: bool,
        start: usize,
    ) {
        let q = self.filter.text().trim().to_lowercase();
        let unit = if kind == Kind::Plugins {
            "skills"
        } else if kind == Kind::Resources {
            "entries"
        } else {
            "tools"
        };
        // Resource summaries contain counts such as “3 templates”. Searching
        // for templates should only match those rows, not their siblings.
        let group_hit = |g: &Group| {
            if kind == Kind::Resources {
                q.is_empty() || g.name.to_lowercase().contains(&q)
            } else {
                g.matches(&q)
            }
        };
        let hits: Vec<_> = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| group_hit(g) || g.tools.iter().any(|t| t.matches(&q)))
            .collect();
        let active = selected
            .filter(|i| hits.iter().any(|(j, _)| i == j))
            .or_else(|| hits.first().map(|(i, _)| *i));
        self.count.set_text(&format!(
            "{} / {} {}",
            hits.len(),
            groups.len(),
            match (kind, groups.len()) {
                (Kind::Mcp | Kind::Resources, 1) => "server",
                (Kind::Mcp | Kind::Resources, _) => "servers",
                (Kind::Apps, 1) => "app",
                (Kind::Apps, _) => "apps",
                (Kind::Plugins, 1) => "plugin",
                (Kind::Plugins, _) => "plugins",
            }
        ));
        self.message(if partial {
            "Some details are unavailable. Refresh to try again."
        } else if kind == Kind::Plugins {
            "Choose a skill to attach it to the draft.  ·  Ctrl+F to search"
        } else if kind == Kind::Resources {
            "Read opens a text preview. Templates are listed for reference only."
        } else {
            "Select a tool to insert its name in your draft.  ·  Ctrl+F to search"
        });
        if selected.is_none() {
            clear(&self.groups);
            self.left.vadjustment().set_value(0.);
            for (i, g) in &hits {
                let b = gtk::Button::new();
                b.add_css_class("tool-group");
                let line = gtk::Box::new(V, 3);
                let label = ui::short(&g.name);
                label.add_css_class("title");
                line.append(&label);
                let status = ui::short(&format!("{}  ·  {}", g.state, g.tools.len()));
                status.add_css_class("minor");
                line.append(&status);
                b.set_child(Some(&line));
                b.set_tooltip_text(Some(&format!(
                    "{}\n{}  ·  {} {unit}",
                    if kind == Kind::Plugins {
                        &g.id
                    } else {
                        &g.name
                    },
                    g.state,
                    g.tools.len()
                )));
                action(&self.tx, &b, Action::Select(serial, *i));
                self.groups.append(&b);
            }
        }
        let mut row = self.groups.first_child();
        for (i, _) in &hits {
            if let Some(b) = row {
                if active == Some(*i) {
                    b.add_css_class("picked")
                } else {
                    b.remove_css_class("picked")
                }
                row = b.next_sibling();
            }
        }
        clear(&self.details);
        self.right.vadjustment().set_value(0.);
        let Some(i) = active else {
            self.details.append(&lines(
                if !groups.is_empty() {
                    "No matches. Try another name or description."
                } else if matches!(kind, Kind::Mcp | Kind::Resources) {
                    "Codex reported no MCP servers."
                } else if kind == Kind::Plugins {
                    if partial {
                        "The plugin list is incomplete. Try refreshing."
                    } else {
                        "Codex reported no installed plugins."
                    }
                } else {
                    "Codex reported no installed apps."
                },
                "title",
            ));
            self.message("Refresh to check again.  ·  Esc to close");
            return;
        };
        let g = &groups[i];
        let title = gtk::Box::new(H, 8);
        let name = ui::short(&g.name);
        name.add_css_class("title");
        name.set_tooltip_text(Some(&g.name));
        title.append(&name);
        if kind == Kind::Apps && g.enabled {
            let add = gtk::Button::new();
            press::key(&add, &ui::label("MENTION", "action"), Style::Key);
            action(&self.tx, &add, Action::Insert(serial, i, None));
            title.append(&add);
        } else {
            title.append(&ui::label(g.state, "section"));
        }
        self.details.append(&title);
        if !g.description.is_empty() {
            self.details.append(&lines(&g.description, "minor"))
        }
        if g.tools.is_empty() {
            self.details.append(&lines(
                if kind == Kind::Plugins {
                    "No skills listed for this chat. Check Apps and MCP servers for other tools."
                } else if kind == Kind::Resources {
                    "No MCP resources or templates listed by this server."
                } else if g.enabled || kind == Kind::Mcp {
                    "No tools listed."
                } else {
                    "This app is unavailable in this chat."
                },
                "minor",
            ));
            return;
        }
        // Large tool collections can contain hundreds of long descriptions.
        // Search all of them but lay out only the visible page.
        const PAGE: usize = 30;
        let all = group_hit(g);
        let tools: Vec<_> = g
            .tools
            .iter()
            .enumerate()
            .filter(|(_, t)| all || t.matches(&q))
            .collect();
        let start = if start < tools.len() { start } else { 0 };
        if tools.len() > PAGE {
            let nav = gtk::Box::new(H, 8);
            let prev = gtk::Button::with_label("‹ Prev");
            let next = gtk::Button::with_label("Next ›");
            prev.set_sensitive(start > 0);
            next.set_sensitive(start + PAGE < tools.len());
            action(
                &self.tx,
                &prev,
                Action::Page(serial, i, start.saturating_sub(PAGE)),
            );
            action(&self.tx, &next, Action::Page(serial, i, start + PAGE));
            let text = ui::short(&format!(
                "{}–{} of {} {unit}",
                start + 1,
                (start + PAGE).min(tools.len()),
                tools.len()
            ));
            text.add_css_class("minor");
            nav.append(&text);
            nav.append(&prev);
            nav.append(&next);
            self.details.append(&nav);
        }
        for (j, tool) in tools.into_iter().skip(start).take(PAGE) {
            let b = gtk::Button::new();
            b.add_css_class("catalog-tool");
            let enabled = g.enabled && tool.enabled;
            b.set_sensitive(enabled);
            let content = gtk::Box::new(V, 4);
            let head = gtk::Box::new(H, 6);
            let name = ui::short(&tool.name);
            name.add_css_class("section");
            head.append(&name);
            head.append(&ui::label(
                if let Source::Resource(r) = &tool.source {
                    r.action(enabled)
                } else if !enabled {
                    "UNAVAILABLE"
                } else if kind == Kind::Plugins {
                    "+ ATTACH"
                } else {
                    "+ INSERT"
                },
                "minor",
            ));
            content.append(&head);
            if let Source::Resource(r) = &tool.source {
                let uri = ui::short(&r.caption());
                uri.add_css_class("minor");
                content.append(&uri);
            }
            if !tool.description.is_empty() {
                let desc = lines(&tool.description, "minor");
                desc.set_lines(3);
                desc.set_ellipsize(gtk::pango::EllipsizeMode::End);
                content.append(&desc);
            }
            b.set_child(Some(&content));
            if let Source::Resource(r) = &tool.source {
                b.set_tooltip_text(Some(&format!(
                    "{}\n{}\n{}",
                    tool.name,
                    r.caption(),
                    tool.description
                )));
                if enabled {
                    action(&self.tx, &b, Action::Read(serial, i, j));
                }
            } else {
                b.set_tooltip_text(Some(&format!("{}\n{}", tool.name, tool.description)));
                action(&self.tx, &b, Action::Insert(serial, i, Some(j)));
            }
            self.details.append(&b);
        }
    }
}
