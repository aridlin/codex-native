use super::{Action, amount, count, days, duration, plot};
use crate::{
    Client, Event, emit, icons,
    press::{self, Style},
    transcript::items,
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use serde_json::Value;

pub(super) struct Panel {
    window: gtk::Window,
    account: gtk::Button,
    chat: gtk::Button,
    limits: gtk::Label,
    detail: gtk::Box,
    footer: gtk::Label,
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

fn facts(info: &[(&str, String)]) -> gtk::Box {
    let cells = gtk::Box::new(H, 8);
    cells.set_homogeneous(true);
    for (name, value) in info {
        let col = gtk::Box::new(V, 3);
        col.add_css_class("stats-cell");
        col.append(&ui::label(name, "minor"));
        let val = ui::short(value);
        val.set_tooltip_text(Some(value));
        val.set_selectable(true);
        val.add_css_class("stats-number");
        col.append(&val);
        cells.append(&col);
    }
    cells
}
fn mount(content: &gtk::Box, child: &impl IsA<gtk::Widget>) {
    while let Some(w) = content.first_child() {
        content.remove(&w);
    }
    content.append(child);
}
fn clean(v: &Value) -> String {
    v.as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect()
}

impl Panel {
    pub fn open(c: &Client, g: u64, chat_enabled: bool) -> Self {
        let window = gtk::Window::builder()
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Codex usage")
            .default_width(680)
            .default_height(453)
            .build();
        let body = gtk::Box::new(V, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(29);
        let head = gtk::Box::new(H, 8);
        let title = ui::label("USAGE    /", "section");
        title.set_hexpand(true);
        head.append(&title);
        let tab = |label: &str, thread: bool| {
            let b = gtk::Button::with_label(label);
            b.add_css_class("usage-tab");
            let tx = c.active.tx.clone();
            b.connect_clicked(move |_| emit(&tx, Event::Stats(Action::Load(g, thread))));
            head.append(&b);
            b
        };
        let account = tab("Account", false);
        let chat = tab("This chat", true);
        chat.set_sensitive(chat_enabled);
        if !chat_enabled {
            chat.set_tooltip_text(Some("Open a saved Codex chat to inspect its usage"));
        }
        let refresh = icons::button("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Refresh  ·  F5"));
        let tx = c.active.tx.clone();
        let current = chat.clone();
        refresh.connect_clicked(move |_| {
            emit(
                &tx,
                Event::Stats(Action::Load(g, current.has_css_class("current"))),
            )
        });
        head.append(&refresh);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let w = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);
        let limits = ui::label("", "stats-limits");
        limits.set_width_chars(1);
        limits.set_wrap(true);
        limits.set_selectable(true);
        body.append(&limits);
        let detail = gtk::Box::new(V, 10);
        detail.set_margin_end(6);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&detail)
            .vexpand(true)
            .min_content_height(128)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        body.append(&scroll);
        let footer = ui::short("");
        footer.add_css_class("minor");
        footer.add_css_class("task-footnote");
        body.append(&footer);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let keys = gtk::EventControllerKey::new();
        let w = window.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            if k == gdk::Key::Escape
                && let Some(w) = w.upgrade()
            {
                w.close();
            } else if k == gdk::Key::F5 {
                refresh.emit_clicked();
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        let tx = c.active.tx.clone();
        window.connect_close_request(move |_| {
            emit(&tx, Event::Stats(Action::Close(g)));
            glib::Propagation::Proceed
        });
        window.present();
        Self {
            window,
            account,
            chat,
            limits,
            detail,
            footer,
        }
    }
    pub fn limits(&self, c: &Client) {
        let summary = c.ui.usage.summary();
        let mut lines = summary
            .lines()
            .skip(1)
            .map(String::from)
            .collect::<Vec<_>>();
        if !c.web.active
            && let Some(r) = c.active.budget.reserve
        {
            let available =
                c.ui.usage
                    .meter()
                    .lookup(r.window)
                    .map(|w| format!("{} points to stopper", w.left().saturating_sub(r.left)))
                    .unwrap_or_else(|| "Reading unavailable".into());
            lines.push(format!("Keep {}%   ·   {available}", r.left));
        }
        self.limits.set_text(&lines.join("\n"));
    }
    pub fn prepare(&self, c: &Client, thread: bool) {
        self.limits(c);
        for (b, current) in [(&self.chat, thread), (&self.account, !thread)] {
            if current {
                b.add_css_class("current");
            } else {
                b.remove_css_class("current");
            }
        }
        self.footer.set_text(if thread {
            "Estimates apply to this Codex chat."
        } else {
            "Account history and allowance use different units."
        });
        mount(&self.detail, &ui::label("Loading usage…", "minor"));
    }
    pub fn unavailable(&self, message: &str) {
        let l = ui::label(message, "minor");
        l.set_wrap(true);
        l.set_margin_top(15);
        mount(&self.detail, &l);
        self.footer
            .set_text("Use /status for local token counts. Press F5 to retry.");
    }
    pub fn account(&self, data: &Value) {
        let s = &data["summary"];
        mount(
            &self.detail,
            &facts(&[
                ("Lifetime tokens", count(&s["lifetimeTokens"])),
                ("Peak day", count(&s["peakDailyTokens"])),
                ("Streak · days", count(&s["currentStreakDays"])),
                ("Longest turn", duration(&s["longestRunningTurnSec"])),
            ]),
        );
        let buckets = days(data);
        if buckets.is_empty() {
            self.detail
                .append(&ui::label("No daily activity returned.", "minor"));
        } else {
            self.detail.append(&plot::chart(buckets));
        }
        let best = s["longestStreakDays"]
            .as_u64()
            .map(|n| format!("Best streak  {n} days     ·     "))
            .unwrap_or_default();
        self.footer.set_text(&format!(
            "{best}Only reported days shown     ·     F5  Refresh"
        ));
    }
    pub fn thread(&self, data: &Value) {
        mount(
            &self.detail,
            &facts(&[
                (
                    "Est. credits",
                    amount(&data["estimatedUsageCreditsMicros"], false),
                ),
                ("Est. USD", amount(&data["estimatedUsageUsdMicros"], true)),
                ("Native USD", amount(&data["nativeUsageUsdMicros"], true)),
            ]),
        );
        let groups = items(&data["groups"]);
        if groups.is_empty() {
            self.detail
                .append(&ui::label("No model breakdown available.", "minor"));
        }
        for group in groups.iter().take(128) {
            let mut labels = Vec::new();
            for field in ["model", "reasoningEffort", "speed"] {
                let s = clean(&group[field]);
                if !s.trim().is_empty() {
                    labels.push(s);
                }
            }
            if labels.is_empty() {
                labels.push("Model not reported".into());
            }
            let row = gtk::Box::new(H, 6);
            let name = ui::short(&labels.join("  ·  "));
            name.add_css_class("section");
            name.set_tooltip_text(Some(&name.text()));
            row.append(&name);
            row.append(&ui::label(
                &format!(
                    "{} est. credits",
                    amount(&group["estimatedUsageCreditsMicros"], false)
                ),
                "minor",
            ));
            self.detail.append(&row);
            self.detail.append(&facts(&[
                ("Input", count(&group["inputTokens"])),
                ("Cached", count(&group["cachedInputTokens"])),
                ("New input", count(&group["netNewInputTokens"])),
                ("Output", count(&group["outputTokens"])),
                ("Total", count(&group["totalTokens"])),
            ]));
        }
        self.footer.set_text(if groups.len() > 128 {
            "First 128 groups shown. Totals cover the whole chat."
        } else {
            "Native USD is separate from estimates. A dash means unavailable."
        });
    }
}
