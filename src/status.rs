//! Read-only snapshot. Keep account windows separate from thread token counts.
use crate::{Client, press, server::Reviewer, ui};
use gtk::{gdk, glib, prelude::*};
use serde_json::Value;

pub(crate) fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(',');
        }
        s.push(ch);
    }
    s
}

fn count(value: &Value) -> String {
    value.as_u64().map(number).unwrap_or_else(|| "—".into())
}

fn key(text: &str, style: press::Style) -> gtk::Button {
    let button = gtk::Button::new();
    press::key(&button, &ui::label(text, "action"), style);
    button
}

fn folder(path: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&ui::label("FOLDER", "section"));
    if path.is_empty() || path.contains('\0') {
        row.append(&ui::label("No chat folder yet", "minor"));
        return row;
    }
    let text = ui::short(path);
    text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    text.set_single_line_mode(true);
    text.set_tooltip_text(Some(path));
    text.set_selectable(true);
    row.append(&text);
    let copy = gtk::Button::new();
    let caption = ui::label("COPY PATH", "action");
    press::key(&copy, &caption, press::Style::Key);
    let path = path.to_owned();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&path);
        caption.set_text("COPIED");
    });
    row.append(&copy);
    row
}

fn tokens(snapshot: &Value) -> gtk::Overlay {
    let grid = gtk::Grid::builder()
        .margin_top(11)
        .margin_bottom(11)
        .margin_start(16)
        .margin_end(27)
        .column_spacing(16)
        .row_spacing(4)
        .build();
    let headings = ["TOKENS", "CHAT TOTAL", "LAST MODEL CALL"];
    for (i, heading) in headings.into_iter().enumerate() {
        let label = ui::label(heading, "section");
        label.set_hexpand(true);
        if i != 0 {
            label.set_xalign(1.0);
        }
        grid.attach(&label, i as i32, 0, 1, 1);
    }
    if snapshot["total"].is_object() || snapshot["last"].is_object() {
        let mut row = 1;
        for (caption, field, style) in [
            ("Input", "inputTokens", ""),
            ("   Cached input", "cachedInputTokens", "minor"),
            ("   Cache writes", "cacheWriteInputTokens", "minor"),
            ("Output", "outputTokens", ""),
            ("   Reasoning output", "reasoningOutputTokens", "minor"),
            ("Total", "totalTokens", "title"),
        ] {
            if field == "cacheWriteInputTokens"
                && ["total", "last"]
                    .iter()
                    .all(|side| snapshot[*side][field].as_u64().unwrap_or(0) == 0)
            {
                continue;
            }
            grid.attach(&ui::label(caption, style), 0, row, 1, 1);
            for (col, side) in [(1, "total"), (2, "last")] {
                let text = ui::label(&count(&snapshot[side][field]), style);
                text.set_xalign(1.0);
                text.set_selectable(true);
                grid.attach(&text, col, row, 1, 1);
            }
            row += 1;
        }
    } else {
        let missing = ui::label(
            "Codex has not reported token usage for this chat yet.",
            "minor",
        );
        missing.set_wrap(true);
        grid.attach(&missing, 0, 1, 3, 1);
    }
    press::plate(&grid, &grid, press::Style::Panel)
}

impl Client {
    pub fn status(&self) {
        let window = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .title("Codex status")
            .modal(true)
            .destroy_with_parent(true)
            .default_width(605)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(14);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        let heading = ui::label("CODEX   /   STATUS", "section");
        heading.set_hexpand(true);
        title.append(&heading);
        let activity = key("USAGE", press::Style::Key);
        let weak = window.downgrade();
        let tx = self.active.tx.clone();
        activity.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
                crate::emit(&tx, crate::Event::Stats(crate::stats::Action::Open));
            }
        });
        title.append(&activity);
        let close = key("CLOSE", press::Style::Primary);
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });
        title.append(&close);
        body.append(&title);

        let selected = self
            .model()
            .and_then(|m| m["model"].as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (!self.active.active_model.is_empty()).then_some(self.active.active_model.as_str())
            })
            .unwrap_or("Default");
        let effort = self
            .active
            .efforts
            .get((self.ui.effort.selected() as usize).wrapping_sub(1))
            .map(String::as_str)
            .unwrap_or("Default");
        let (selected, effort) = self
            .active
            .picker
            .current()
            .map_or((selected, effort), |(m, e)| {
                (m, if e.is_empty() { "Session setting" } else { e })
            });
        if self.active.picker.current().is_some() {
            body.append(&ui::label("Live override  ·  This turn only", "minor"));
        }
        let sandbox = if self.ui.mode.selected() == 1 {
            "Workspace write"
        } else {
            "Read only"
        };
        let reviewer = match self.ui.reviewer() {
            Reviewer::Manual => "Ask me",
            Reviewer::Automatic => "Auto review",
        };
        let info = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(14)
            .build();
        for (col, (caption, value)) in [
            ("MODEL", selected),
            ("REASONING", effort),
            ("SANDBOX", sandbox),
            ("APPROVALS", reviewer),
        ]
        .into_iter()
        .enumerate()
        {
            let text = ui::label(&value.replace('\0', "�"), "");
            text.set_selectable(true);
            text.set_single_line_mode(true);
            if col < 2 {
                text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                text.set_width_chars(if col == 0 { 14 } else { 9 });
                text.set_hexpand(true);
                text.set_tooltip_text(Some(&text.text()));
            }
            info.attach(&ui::label(caption, "section"), col as i32, 0, 1, 1);
            info.attach(&text, col as i32, 1, 1, 1);
        }
        body.append(&info);
        body.append(&folder(&self.active.path));
        body.append(&tokens(&self.active.tokens));
        let context = self.active.tokens["modelContextWindow"]
            .as_u64()
            .filter(|n| *n > 0)
            .map(|n| format!("{} tokens", number(n)))
            .unwrap_or_else(|| "Not reported".into());
        body.append(&ui::label(&format!("Context window   {context}"), ""));
        let budget = &self.active.budget;
        let mut limits = Vec::new();
        if let Some(limit) = budget.limit {
            limits.push(format!(
                "Chat cap   {} / {} tokens used",
                number(budget.used),
                number(limit)
            ));
        }
        if let Some(reserve) = budget.reserve {
            let duration = match reserve.window {
                10080 => "weekly".to_string(),
                1440 => "daily".to_string(),
                n if n > 0 && n % 60 == 0 => format!("{}h", n / 60),
                n if n > 0 => format!("{n} min"),
                _ => "account".to_string(),
            };
            limits.push(format!(
                "Reserve   {}% of {duration} allowance",
                reserve.left
            ));
        }
        if !limits.is_empty() {
            body.append(&ui::label(&limits.join("\n"), "minor"));
        }
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let summary = self.ui.usage.summary();
        let mut lines = summary.lines();
        if let Some(label) = lines.next() {
            body.append(&ui::label(&label.to_uppercase(), "section"));
        }
        let allowance = ui::label(&lines.collect::<Vec<_>>().join("\n"), "");
        allowance.set_wrap(true);
        allowance.set_selectable(true);
        body.append(&allowance);

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(495)
            .child(&body)
            .build();
        window.set_child(Some(&scroll));
        let keys = gtk::EventControllerKey::new();
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(window) = weak.upgrade()
            {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        close.grab_focus();
        window.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn token_counts_distinguish_zero_and_unavailable_readings() {
        assert_eq!(count(&Value::Null), "—");
        assert_eq!(count(&json!(-1)), "—");
        assert_eq!(count(&json!(0)), "0");
        assert_eq!(count(&json!(1234567)), "1,234,567");
        assert_eq!(number(u64::MAX), "18,446,744,073,709,551,615");
    }
}
