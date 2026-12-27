// Left rail is reported account usage. The independent right rail is a
// per-conversation token budget. Only releasing the drag commits its value.
use crate::{Event, Sender, emit};
use gtk::{
    accessible::{Property, State},
    cairo, gdk, glib,
    prelude::*,
};
use serde_json::Value;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Window {
    used: u32,
    minutes: Option<i64>,
    reset: Option<i64>,
}

impl Window {
    fn read(value: &Value, prior: Option<Self>) -> Option<Self> {
        let used = u32::try_from(value["usedPercent"].as_i64()?).ok()?;
        let minutes = value["windowDurationMins"]
            .as_i64()
            .filter(|&n| n > 0)
            .or_else(|| prior.and_then(|w| w.minutes));
        let reset = value["resetsAt"].as_i64().filter(|&t| t > 0).or_else(|| {
            prior
                .filter(|old| old.minutes == minutes)
                .and_then(|w| w.reset)
        });
        Some(Self {
            used,
            minutes,
            reset,
        })
    }

    fn detail(self, fallback: &str) -> String {
        let duration = match self.minutes {
            Some(10080) => "Weekly".to_owned(),
            Some(1440) => "Daily".to_owned(),
            Some(n) if n % 1440 == 0 => format!("{} days", n / 1440),
            Some(n) if n % 60 == 0 => format!("{}h", n / 60),
            Some(n) => format!("{n} min"),
            None => fallback.to_owned(),
        };
        let mut line = format!("{duration} · {}% used", self.used);
        if let Some(time) = self
            .reset
            .and_then(|t| glib::DateTime::from_unix_local(t).ok())
            .and_then(|t| t.format("%a %d %b, %H:%M").ok())
        {
            line.push_str(&format!(" · reset {time}"));
        }
        line
    }
}

type Readings = [Option<Window>; 2];

fn readings(data: &Value, prior: Readings) -> Readings {
    // Per-model quota notifications must not replace the ordinary Codex limit.
    let bucket = data["rateLimitsByLimitId"]["codex"]
        .as_object()
        .or_else(|| {
            data["rateLimits"].as_object().filter(|v| {
                matches!(
                    v.get("limitId").and_then(Value::as_str),
                    None | Some("" | "codex")
                )
            })
        });
    let Some(bucket) = bucket else { return prior };
    // Notifications are sparse. A missing window says nothing about its usage.
    std::array::from_fn(|i| {
        let value = bucket.get(["primary", "secondary"][i]);
        value.and_then(|v| Window::read(v, prior[i])).or(prior[i])
    })
}

fn pro_plan(plan: &str) -> bool {
    matches!(
        plan.trim()
            .to_ascii_lowercase()
            .replace(['_', '-', ' '], "")
            .as_str(),
        "pro" | "prolite" | "promax"
    )
}

fn reported_plan(data: &Value) -> Option<&str> {
    data["rateLimitsByLimitId"]["codex"]["planType"]
        .as_str()
        .or_else(|| data["rateLimits"]["planType"].as_str())
        .or_else(|| data["planType"].as_str())
}

// The server can swap window slots. Prefer a reported seven-day duration
// over slot names, then the relative durations, falling back to slot order.
fn main_slot(values: Readings, pro: bool, mode: u32) -> usize {
    let [a, b] = values;
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) => (a.minutes, b.minutes),
        (None, Some(_)) => return 1,
        _ => return 0,
    };
    let weekly = match (a, b) {
        (_, Some(10080)) => 1,
        (Some(10080), _) => 0,
        (Some(first), Some(second)) if first > second => 0,
        (None, Some(second)) if second < 10080 => 0,
        _ => 1,
    };
    if mode == 1 || (mode == 0 && pro) {
        weekly
    } else {
        1 - weekly
    }
}

fn show_both(mode: u32, pro: bool) -> bool {
    mode == 2 || (mode == 0 && !pro)
}

pub struct Usage {
    values: Cell<Readings>,
    displayed: Rc<Cell<Readings>>,
    mode: Cell<u32>,
    pro: Cell<bool>,
    account: gtk::DrawingArea,
    slider: Rc<Slider>,
}

impl Usage {
    pub fn new(tx: &Sender) -> Self {
        let values = Rc::new(Cell::new([None; 2]));
        let area = gtk::DrawingArea::new();
        area.set_content_width(10);
        area.set_halign(gtk::Align::Start);
        area.set_valign(gtk::Align::Fill);
        area.set_accessible_role(gtk::AccessibleRole::Meter);
        area.update_property(&[
            Property::Label("Codex usage"),
            Property::ValueMin(0.),
            Property::ValueMax(100.),
        ]);
        let state = values.clone();
        area.set_draw_func(move |_, c, w, h| {
            let [primary, secondary]: Readings = state.get();
            draw(
                c,
                w,
                h,
                primary.map(|v| v.used as f64),
                primary.is_some_and(|v| v.used >= 100),
                false,
            );
            if let Some(window) = secondary {
                let y = position(h, window.used);
                c.move_to(0., y - 6.);
                c.line_to(9., y);
                c.line_to(0., y + 6.);
                c.close_path();
                c.set_line_width(2.);
                c.set_source_rgb(0.012, 0.11, 0.063);
                let _ = c.stroke_preserve();
                c.set_source_rgb(1., 0.57, 0.51);
                let _ = c.fill();
            }
        });
        let usage = Self {
            values: Cell::default(),
            displayed: values,
            mode: Cell::new(0),
            pro: Cell::new(false),
            account: area,
            slider: Slider::new(tx),
        };
        usage.unavailable();
        usage
    }

    pub fn mount(&self, parent: &gtk::Overlay) {
        parent.add_overlay(&self.account);
        parent.add_overlay(&self.slider.area);
        parent.add_overlay(&self.slider.tip);
    }

    pub fn budget(&self, limit: Option<u64>, used: u64, max: u64, enabled: bool) {
        let next = Budget {
            limit,
            used,
            max,
            enabled: enabled && max > 0,
        };
        if self.slider.committed.replace(next) != next {
            if !next.enabled {
                self.slider.drag.set(None);
            }
            self.slider.refresh();
        }
    }

    pub fn display(&self, mode: u32) {
        let mode = if mode <= 3 { mode } else { 0 };
        if self.mode.replace(mode) != mode {
            self.refresh();
        }
    }

    pub fn plan(&self, plan: &str) {
        if !plan.trim().is_empty() {
            let pro = pro_plan(plan);
            if self.pro.replace(pro) != pro {
                self.refresh();
            }
        }
    }

    pub fn snapshot(&self, data: &Value) {
        self.values.set(readings(data, [None; 2]));
        if let Some(plan) = reported_plan(data) {
            self.pro.set(pro_plan(plan));
        }
        self.refresh();
    }

    pub fn update(&self, data: &Value) {
        let old = self.values.get();
        let next = readings(data, old);
        let pro = reported_plan(data)
            .map(pro_plan)
            .unwrap_or_else(|| self.pro.get());
        if self.pro.replace(pro) != pro || old != next {
            self.values.set(next);
            self.refresh();
        }
    }

    pub fn unavailable(&self) {
        self.values.set([None; 2]);
        self.pro.set(false);
        self.refresh();
    }

    pub fn summary(&self) -> String {
        let values = self.values.get();
        let first = main_slot(values, self.pro.get(), self.mode.get());
        let mark = if show_both(self.mode.get(), self.pro.get()) {
            "Triangle"
        } else {
            "Other"
        };
        let mut lines = vec!["Codex usage".to_owned()];
        for (index, label) in [(first, "Hatch"), (1 - first, mark)] {
            if index != first && values[index].is_none() {
                continue;
            }
            let name = ["Primary", "Secondary"][index];
            let info = values[index]
                .map(|w| w.detail(name))
                .unwrap_or_else(|| format!("{name} · unavailable"));
            lines.push(format!("{label}  ·  {info}"));
        }
        lines.join("\n")
    }

    fn refresh(&self) {
        let values = self.values.get();
        let first = main_slot(values, self.pro.get(), self.mode.get());
        let second = if show_both(self.mode.get(), self.pro.get()) {
            values[1 - first]
        } else {
            None
        };
        let next = [values[first], second];
        self.displayed.set(next);
        let tip = self.summary();
        self.account.set_tooltip_text(Some(&tip));
        if let Some(window) = next[0] {
            self.account
                .update_property(&[Property::ValueNow(f64::from(window.used.min(100)))]);
        } else {
            self.account
                .reset_property(gtk::AccessibleProperty::ValueNow);
        }
        self.account.update_property(&[Property::ValueText(&tip)]);
        self.account.queue_draw();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Budget {
    limit: Option<u64>,
    used: u64,
    max: u64,
    enabled: bool,
}

impl Budget {
    fn step(self) -> u32 {
        self.limit.map_or(100, |limit| {
            ((u128::from(limit) * 100 + u128::from(self.max) / 2) / u128::from(self.max.max(1)))
                .clamp(1, 99) as u32
        })
    }

    fn tokens(self, step: u32) -> Option<u64> {
        (step < 100)
            .then(|| ((u128::from(self.max) * u128::from(step.max(1))).div_ceil(100)) as u64)
    }

    fn caption(self) -> String {
        match self.limit {
            None => "Unlimited".to_string(),
            Some(limit) if limit > self.max => format!("{} tokens · above scale", grouped(limit)),
            Some(limit) if self.tokens(self.step()) != Some(limit) => {
                format!("{} tokens · exact limit", grouped(limit))
            }
            Some(limit) => format!("{} tokens · {}% of scale", grouped(limit), self.step()),
        }
    }
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut result = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(' ');
        }
        result.push(c);
    }
    result
}

fn step_at(height: i32, y: f64) -> u32 {
    (100. * (f64::from(height) - 5. - y) / f64::from((height - 10).max(1)))
        .round()
        .clamp(1., 100.) as u32
}

struct Slider {
    area: gtk::DrawingArea,
    tip: gtk::Label,
    committed: Cell<Budget>,
    // Pointer origin plus current step. This intentionally survives normal
    // app refreshes and token deltas which update the committed value.
    drag: Cell<Option<(f64, u32)>>,
}

impl Slider {
    fn new(tx: &Sender) -> Rc<Self> {
        let area = gtk::DrawingArea::new();
        area.set_content_width(16);
        area.set_halign(gtk::Align::End);
        area.set_valign(gtk::Align::Fill);
        area.set_accessible_role(gtk::AccessibleRole::Slider);
        area.update_property(&[
            Property::Label("Chat token budget"),
            Property::Orientation(gtk::Orientation::Vertical),
            Property::ValueMin(1.),
            Property::ValueMax(100.),
        ]);
        let tip = gtk::Label::new(None);
        tip.set_halign(gtk::Align::End);
        tip.set_valign(gtk::Align::Start);
        tip.set_margin_end(20);
        tip.set_visible(false);
        tip.set_can_target(false);
        let slider = Rc::new(Self {
            area,
            tip,
            committed: Cell::default(),
            drag: Cell::default(),
        });
        let weak = Rc::downgrade(&slider);
        slider.area.set_draw_func(move |w, c, width, height| {
            if let Some(s) = weak.upgrade() {
                let active =
                    w.has_visible_focus() || w.state_flags().contains(gtk::StateFlags::PRELIGHT);
                s.paint(c, width, height, active);
            }
        });
        slider
            .area
            .connect_state_flags_changed(|w, _| w.queue_draw());
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        let weak = Rc::downgrade(&slider);
        drag.connect_drag_begin(move |gesture, _, y| {
            if let Some(s) = weak.upgrade()
                && s.committed.get().enabled
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                s.area.grab_focus();
                s.drag.set(Some((y, step_at(s.area.height(), y))));
                s.refresh();
            }
        });
        let weak = Rc::downgrade(&slider);
        drag.connect_drag_update(move |_, _, dy| {
            if let Some(s) = weak.upgrade()
                && let Some((origin, old)) = s.drag.get()
            {
                let step = step_at(s.area.height(), origin + dy);
                if old != step {
                    s.drag.set(Some((origin, step)));
                    s.refresh();
                }
            }
        });
        let weak = Rc::downgrade(&slider);
        let sender = tx.clone();
        drag.connect_drag_end(move |_, _, dy| {
            if let Some(s) = weak.upgrade()
                && let Some((origin, _)) = s.drag.take()
            {
                s.commit(&sender, step_at(s.area.height(), origin + dy));
            }
        });
        let weak = Rc::downgrade(&slider);
        drag.connect_cancel(move |_, _| {
            if let Some(s) = weak.upgrade() {
                s.drag.set(None);
                s.refresh();
            }
        });
        slider.area.add_controller(drag);
        let keyboard = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&slider);
        let sender = tx.clone();
        keyboard.connect_key_pressed(move |_, key, _, mods| {
            let Some(s) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !s.committed.get().enabled
                || mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK)
            {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::Escape && s.drag.take().is_some() {
                s.refresh();
                return glib::Propagation::Stop;
            }
            if s.drag.get().is_some() {
                return glib::Propagation::Proceed;
            }
            let step = s.committed.get().step();
            let next = match key {
                gdk::Key::Up | gdk::Key::Right => step + 1,
                gdk::Key::Down | gdk::Key::Left => step.saturating_sub(1),
                gdk::Key::Page_Up => step + 10,
                gdk::Key::Page_Down => step.saturating_sub(10),
                gdk::Key::Home => 1,
                gdk::Key::End => 100,
                _ => return glib::Propagation::Proceed,
            };
            s.commit(&sender, next.clamp(1, 100));
            glib::Propagation::Stop
        });
        slider.area.add_controller(keyboard);
        slider.refresh();
        slider
    }
    fn shown(&self) -> Budget {
        let mut budget = self.committed.get();
        if let Some((_, step)) = self.drag.get() {
            budget.limit = budget.tokens(step);
        }
        budget
    }
    fn commit(&self, tx: &Sender, step: u32) {
        let data = self.committed.get();
        if data.enabled && step != data.step() {
            emit(tx, Event::SetLimit(data.tokens(step)));
        }
        self.refresh();
    }
    fn refresh(&self) {
        let b = self.shown();
        let active = self.drag.get().is_some();
        let summary = if b.enabled {
            format!(
                "Chat budget · {}\n{} used · scale {} tokens\nDrag or use ↑ and ↓ · End for unlimited",
                b.caption(),
                grouped(b.used),
                grouped(b.max)
            )
        } else {
            "Chat token budget is available in Codex only".to_owned()
        };
        self.area.set_focusable(b.enabled);
        self.area.set_cursor_from_name(Some(if b.enabled {
            "ns-resize"
        } else {
            "not-allowed"
        }));
        self.area.update_state(&[State::Disabled(!b.enabled)]);
        self.area
            .set_tooltip_text((!active).then_some(summary.as_str()));
        self.area.update_property(&[Property::ValueText(&summary)]);
        if b.enabled {
            self.area
                .update_property(&[Property::ValueNow(f64::from(b.step()))]);
        } else {
            self.area.reset_property(gtk::AccessibleProperty::ValueNow);
        }
        if active {
            let height = self.area.height();
            self.tip.set_markup(&format!(
                "<span weight='bold' background='#86ee76' foreground='#031c10'>  {}  </span>",
                b.caption()
            ));
            self.tip.set_margin_top(
                (position(height, b.step()) as i32 - 10).clamp(0, (height - 24).max(0)),
            );
        }
        self.tip.set_visible(active);
        self.area.queue_draw();
    }
    fn paint(&self, c: &cairo::Context, w: i32, h: i32, focus: bool) {
        let b = self.shown();
        let used = b.enabled.then(|| 100. * b.used as f64 / b.max as f64);
        let over = b.limit.is_some_and(|limit| b.used >= limit);
        let width = f64::from(w);
        if b.limit.is_none() && !focus && self.drag.get().is_none() {
            // Cover the stock hatch on the paper beneath the overlay.
            c.set_antialias(cairo::Antialias::None);
            c.set_source_rgb(0.012, 0.11, 0.063);
            let _ = c.paint();
            c.translate(width, 0.);
            c.scale(-1., 1.);
        } else {
            draw(c, w, h, used, over, true);
        }
        if !b.enabled {
            c.set_source_rgb(0.28, 0.55, 0.37);
            let y = f64::from(h) / 2.;
            c.move_to(4., y - 4.);
            c.line_to(12., y + 4.);
            c.move_to(4., y + 4.);
            c.line_to(12., y - 4.);
            c.set_line_width(2.);
            let _ = c.stroke();
            return;
        }
        let y = position(h, b.step());
        if focus || self.drag.get().is_some() {
            c.set_source_rgb(0.525, 0.933, 0.463);
            c.rectangle(width - 1., 0., 1., f64::from(h));
            let _ = c.fill();
        }
        c.move_to(0., y - 5.);
        c.line_to(width - 5., y - 5.);
        c.line_to(width, y);
        c.line_to(width - 5., y + 5.);
        c.line_to(0., y + 5.);
        c.close_path();
        c.set_line_width(2.);
        c.set_source_rgb(0.012, 0.11, 0.063);
        let _ = c.stroke_preserve();
        if self.drag.get().is_some() {
            c.set_source_rgb(0.525, 0.933, 0.463);
        } else {
            c.set_source_rgb(0.957, 0.945, 0.851);
        }
        let _ = c.fill();
        c.set_source_rgb(0.012, 0.11, 0.063);
        for x in [3., 6., 9.] {
            c.rectangle(x, y - 2., 1., 4.);
        }
        let _ = c.fill();
    }
}

// Five pixels of bleed at each end leave space for the end dots. The fill
// edge and every ten-percent registration mark use the same integer grid.
fn position(height: i32, percent: u32) -> f64 {
    5. + (f64::from(height - 10) * f64::from(100 - percent.min(100)) / 100.).round()
}

fn draw(c: &cairo::Context, w: i32, h: i32, percent: Option<f64>, alert: bool, right: bool) {
    if h < 12 {
        return;
    }
    let width = f64::from(w);
    c.set_antialias(cairo::Antialias::None);
    if right {
        c.translate(width, 0.);
        c.scale(-1., 1.);
    }
    let ink = || c.set_source_rgb(0.012, 0.11, 0.063);
    let muted = || c.set_source_rgb(0.129, 0.424, 0.255);
    let paper = || c.set_source_rgb(0.957, 0.945, 0.851);
    let leaf = || c.set_source_rgb(0.525, 0.933, 0.463);
    let rect = |x, y, width, height| {
        c.rectangle(x, y, width, height);
        let _ = c.fill();
    };
    ink();
    rect(0., 0., width, f64::from(h));
    muted();
    rect(width - 1., 0., 1., f64::from(h));

    let cap =
        percent.map(|value| 5. + (f64::from(h - 10) * (1. - value.clamp(0., 100.) / 100.)).round());
    if let Some(y) = cap {
        let _ = c.save();
        c.rectangle(1., y, width - 2., position(h, 0) - y);
        c.clip();
        if alert {
            c.set_source_rgb(1., 0.57, 0.51);
        } else {
            leaf();
        }
        let _ = c.paint();
        ink();
        c.set_line_width(1.);
        for line in (y as i32..h + 10).step_by(4) {
            c.move_to(0., f64::from(line));
            c.line_to(width, f64::from(line) - width);
        }
        let _ = c.stroke();
        let _ = c.restore();
    }

    // Negative dots on filled stock, positive dots on unused stock.
    for step in 0..=10 {
        let y = position(h, step * 10);
        let major = step % 5 == 0;
        let size = if major { 4. } else { 2. };
        let x = width / 2. - size / 2.;
        ink();
        rect(x - 1., y - size / 2. - 1., size + 2., size + 2.);
        match cap {
            None => muted(),
            Some(top) if y >= top => paper(),
            Some(_) if major => leaf(),
            Some(_) => c.set_source_rgb(0.39, 0.68, 0.47),
        }
        rect(x, y - size / 2., size, size);
    }
    if !right && let Some(y) = cap {
        ink();
        rect(0., y - 2., width, 4.);
        paper();
        rect(0., y - 1., width, 2.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefer_codex_and_keep_sparse_windows() {
        let read = json!({
            "rateLimits":{"primary":{"usedPercent":90}},
            "rateLimitsByLimitId":{"codex":{
                "primary":{"usedPercent":16,"windowDurationMins":300,"resetsAt":1950000000},
                "secondary":{"usedPercent":0,"windowDurationMins":10080}
            }}
        });
        let old = readings(&read, [None; 2]);
        assert_eq!(old[0].unwrap().used, 16);
        let event =
            json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":19},"secondary":null}});
        let new = readings(&event, old);
        assert_eq!(
            new[0],
            Some(Window {
                used: 19,
                minutes: Some(300),
                reset: Some(1950000000)
            })
        );
        assert_eq!(new[1], old[1]);
        assert_eq!(new[1].unwrap().detail("Secondary"), "Weekly · 0% used");
        let other = json!({"rateLimits":{"limitId":"extra","primary":{"usedPercent":100}}});
        assert_eq!(readings(&other, new), new);
    }

    #[test]
    fn unavailable_is_distinct_from_zero() {
        let read = json!({"rateLimits":{"primary":{"usedPercent":-1},"secondary":{"resetsAt":2}}});
        assert_eq!(readings(&read, [None; 2]), [None; 2]);
        let legacy = json!({"rateLimits":{"primary":{"usedPercent":0}}});
        assert_eq!(readings(&legacy, [None; 2])[0].unwrap().used, 0);
    }

    #[test]
    fn marks_run_upward_from_zero_to_full() {
        assert_eq!(position(510, 0), 505.);
        assert_eq!(position(510, 30), 355.);
        assert_eq!(position(510, 50), 255.);
        assert_eq!(position(510, 100), 5.);
        assert_eq!(position(510, 101), 5.);
    }

    #[test]
    fn drag_selects_one_hundred_positions() {
        for n in 1..=100 {
            assert_eq!(step_at(505, position(505, n)), n);
        }
        assert_eq!(step_at(505, -30.), 100);
        assert_eq!(step_at(505, 600.), 1);
    }
    #[test]
    fn finite_steps_and_unlimited_round_trip() {
        let mut budget = Budget {
            max: 123_450,
            ..Default::default()
        };
        assert_eq!(budget.tokens(100), None);
        assert_eq!(budget.tokens(1), Some(1235));
        assert_eq!(budget.tokens(50), Some(61725));
        for n in 1..=100 {
            budget.limit = budget.tokens(n);
            assert_eq!(budget.step(), n);
        }
        budget.max = u64::MAX;
        assert!(budget.tokens(99).unwrap() < u64::MAX);
    }

    #[test]
    fn auto_prefers_the_weekly_window_on_pro_in_either_slot() {
        assert!(show_both(0, false));
        assert!(!show_both(0, true));
        assert!(show_both(2, true));
        assert!(!show_both(1, false));
        assert!(!show_both(3, false));
        let short = Some(Window {
            used: 17,
            minutes: Some(300),
            reset: None,
        });
        let week = Some(Window {
            used: 57,
            minutes: Some(10080),
            reset: None,
        });
        for windows in [[short, week], [week, short]] {
            assert_eq!(windows[main_slot(windows, true, 0)], week);
            assert_eq!(windows[main_slot(windows, false, 0)], short);
            assert_eq!(windows[main_slot(windows, false, 1)], week);
            assert_eq!(windows[main_slot(windows, true, 2)], short);
            assert_eq!(windows[main_slot(windows, true, 3)], short);
        }
        assert_eq!(main_slot([None, short], true, 1), 1);
        assert_eq!(main_slot([week, None], false, 3), 0);
    }

    #[test]
    fn recognizes_pro_family_and_sparse_plan_updates() {
        for value in ["Pro", "pro_lite", "Pro-Max", "prolite", "promax"] {
            assert!(pro_plan(value));
        }
        assert!(!pro_plan("self_serve_business_prolite"));
        let event = json!({"rateLimits":{"planType":null}});
        assert_eq!(reported_plan(&event), None);
        let snapshot = json!({"rateLimits":{"planType":"pro_lite"}});
        assert_eq!(reported_plan(&snapshot), Some("pro_lite"));
        let multi = json!({"rateLimitsByLimitId":{"codex":{"planType":"pro"}}});
        assert_eq!(reported_plan(&multi), Some("pro"));
    }
}
