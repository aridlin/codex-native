//! The server can return sparse buckets. Each column represents one
//! reported day and the scale stays fixed while paging through the series.
use super::{Day, number};
use crate::ui;
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    cairo, gdk,
    prelude::*,
};
use std::{cell::Cell, rc::Rc};

const PAGE: usize = 14;

fn bar(c: &cairo::Context, w: i32, h: i32, tokens: u64, peak: u64, selected: bool) {
    c.set_antialias(cairo::Antialias::None);
    let (w, h) = (f64::from(w), f64::from(h));
    c.set_source_rgb(0.026, 0.158, 0.092);
    let _ = c.paint();
    c.set_source_rgb(0.095, 0.30, 0.18);
    for step in 1..=4 {
        c.rectangle(0., (h * step as f64 / 4.).ceil() - 1., w, 1.);
    }
    let _ = c.fill();
    let height = if tokens == 0 {
        1.
    } else {
        (h * tokens as f64 / peak.max(1) as f64).round().max(3.)
    };
    let y = h - height;
    let cut = height.min(w / 4.).min(7.);
    c.move_to(0., h);
    c.line_to(0., y);
    c.line_to(w - cut, y);
    c.line_to(w, y + cut);
    c.line_to(w, h);
    c.close_path();
    c.clip();
    if selected {
        c.set_source_rgb(1., 0.68, 0.38)
    } else {
        c.set_source_rgb(0.53, 0.93, 0.46)
    }
    let _ = c.paint();
    c.set_source_rgba(0.012, 0.11, 0.063, 0.65);
    let mut yy = h - 2.;
    while yy > y + 4. {
        let mut x = if (yy as i32) % 4 == 0 { 0. } else { 2. };
        while x < w {
            c.rectangle(x, yy, if yy > h - height / 3. { 2. } else { 1. }, 1.);
            x += 4.;
        }
        yy -= 2.;
    }
    let _ = c.fill();
}

struct Series {
    days: Vec<Day>,
    peak: u64,
    selected: Cell<usize>,
    bars: gtk::Box,
    range: gtk::Label,
    detail: gtk::Label,
    older: gtk::Button,
    newer: gtk::Button,
}
impl Series {
    fn select(&self, which: usize) {
        let d = &self.days[which];
        self.selected.set(which);
        self.detail
            .set_text(&format!("{}   ·   {} tokens", d.date, number(d.tokens)));
        self.bars.queue_draw();
    }
    fn show(self: &Rc<Self>, end: usize) {
        let start = end.saturating_sub(PAGE);
        let slice = &self.days[start..end];
        self.older.set_sensitive(start > 0);
        self.newer.set_sensitive(end < self.days.len());
        self.range.set_text(&format!(
            "{}  —  {}",
            slice[0].date,
            slice[slice.len() - 1].date
        ));
        while let Some(w) = self.bars.first_child() {
            self.bars.remove(&w);
        }
        self.select(end - 1);
        for (i, day) in slice.iter().enumerate() {
            let index = start + i;
            let col = gtk::Box::new(V, 3);
            let area = gtk::DrawingArea::new();
            area.set_content_height(106);
            area.set_hexpand(true);
            area.set_vexpand(true);
            let weak = Rc::downgrade(self);
            area.set_draw_func(move |_, c, w, h| {
                if let Some(s) = weak.upgrade() {
                    bar(
                        c,
                        w,
                        h,
                        s.days[index].tokens,
                        s.peak,
                        s.selected.get() == index,
                    );
                }
            });
            col.append(&area);
            let date = ui::label(&day.short, "minor");
            date.set_xalign(0.5);
            col.append(&date);
            let b = gtk::Button::new();
            b.add_css_class("day-bucket");
            b.set_child(Some(&col));
            let label = format!("{} · {} tokens", day.date, number(day.tokens));
            b.update_property(&[gtk::accessible::Property::Label(&label)]);
            let weak = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.select(index);
                }
            });
            let motion = gtk::EventControllerMotion::new();
            let weak = Rc::downgrade(self);
            motion.connect_enter(move |_, _, _| {
                if let Some(s) = weak.upgrade() {
                    s.select(index);
                }
            });
            b.add_controller(motion);
            let weak = Rc::downgrade(self);
            b.connect_has_focus_notify(move |b| {
                if b.has_focus()
                    && let Some(s) = weak.upgrade()
                {
                    s.select(index);
                }
            });
            self.bars.append(&b);
        }
    }
}

pub(super) fn chart(days: Vec<Day>) -> gtk::Box {
    let layout = gtk::Box::new(V, 6);
    layout.add_css_class("usage-chart");
    let head = gtk::Box::new(H, 8);
    head.append(&ui::label("DAILY TOKENS", "section"));
    let range = ui::short("");
    range.add_css_class("minor");
    head.append(&range);
    let older = gtk::Button::with_label("‹ Older");
    let newer = gtk::Button::with_label("Newer ›");
    older.add_css_class("usage-page");
    newer.add_css_class("usage-page");
    head.append(&older);
    head.append(&newer);
    layout.append(&head);
    let bars = gtk::Box::new(H, 3);
    bars.set_homogeneous(true);
    layout.append(&bars);
    let peak = days.iter().map(|d| d.tokens).max().unwrap_or_default();
    let bottom = gtk::Box::new(H, 8);
    let detail = ui::short("");
    detail.add_css_class("selected-day");
    bottom.append(&detail);
    bottom.append(&ui::label(&format!("Scale  0 – {}", number(peak)), "minor"));
    layout.append(&bottom);

    let end = Rc::new(Cell::new(days.len()));
    let data = Rc::new(Series {
        days,
        peak,
        selected: Cell::default(),
        bars,
        range,
        detail,
        older,
        newer,
    });
    for (b, back) in [(&data.older, true), (&data.newer, false)] {
        let (weak, end) = (Rc::downgrade(&data), end.clone());
        b.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                let new = if back {
                    end.get().saturating_sub(PAGE)
                } else {
                    (end.get() + PAGE).min(s.days.len())
                };
                if new > 0 {
                    end.set(new);
                    s.show(new);
                }
            }
        });
    }
    data.show(end.get());
    // The parent owns this controller, and the series only owns children.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, _| {
        let n = data.selected.get();
        let start = end.get().saturating_sub(PAGE);
        let to = match k {
            gdk::Key::Left => n.saturating_sub(1),
            gdk::Key::Right => (n + 1).min(data.days.len() - 1),
            gdk::Key::Home => 0,
            gdk::Key::End => data.days.len() - 1,
            _ => return gtk::glib::Propagation::Proceed,
        };
        if to < start || to >= end.get() {
            let last = data.days.len() - (data.days.len() - 1 - to) / PAGE * PAGE;
            end.set(last);
            data.show(last);
        }
        let offset = to - end.get().saturating_sub(PAGE);
        let mut w = data.bars.first_child();
        for _ in 0..offset {
            w = w.and_then(|b| b.next_sibling());
        }
        if let Some(b) = w {
            b.grab_focus();
        }
        data.select(to);
        gtk::glib::Propagation::Stop
    });
    layout.add_controller(keys);
    layout
}
