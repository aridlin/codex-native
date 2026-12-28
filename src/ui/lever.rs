//! The toggle buttons remain the keyboard, accessibility and draft owners.
//! Only the lever's visual position follows the pointer before release.
use super::*;
use gtk::cairo::{Antialias, Context, FontSlant, FontWeight};
use std::cell::RefCell;

const TRAVEL: f64 = 111.;
const HIT: f64 = 0.185;
const REST: f64 = HIT + 0.32;
#[derive(Default)]
struct Slide {
    pos: f64,
    from: f64,
    target: f64,
    drag: Option<(f64, bool)>,
    snap: Option<f64>,
    last: i64,
    ticking: bool,
}
fn edge(chat: bool) -> f64 {
    if chat { 1. } else { 0. }
}
fn release(origin: f64, dx: f64, half: f64, previous: bool) -> bool {
    if dx.abs() < 5. {
        return origin >= half;
    }
    // Small dead band at the middle keeps the last detent on a near miss.
    let center = if previous { 0.46 } else { 0.54 };
    origin + dx >= half + (center - 0.5) * half
}
impl Slide {
    fn step(&mut self, dt: f64) -> bool {
        if self.drag.is_some() {
            self.pos += (self.target - self.pos) * (1. - (-dt / 0.058).exp());
            if (self.pos - self.target).abs() < 0.001 {
                self.pos = self.target;
                return false;
            }
            return true;
        }
        let Some(t) = self.snap.as_mut() else {
            return false;
        };
        *t += dt;
        let delta = self.target - self.from;
        if *t < HIT {
            let u = *t / HIT;
            self.pos = self.from + delta * (0.14 * u + 0.86 * u * u);
        } else {
            let rebound = ((*t - HIT) / 0.105).clamp(0., 1.);
            self.pos = self.target
                - delta * 0.047 * (rebound * std::f64::consts::PI).sin() * (1. - rebound);
        }
        if *t >= REST {
            self.pos = self.target;
            self.snap = None;
            return false;
        }
        true
    }
}
#[derive(Clone)]
struct Motion {
    area: glib::WeakRef<gtk::DrawingArea>,
    slide: Rc<RefCell<Slide>>,
}
impl Motion {
    fn settle(&self, chat: bool) {
        let mut s = self.slide.borrow_mut();
        s.drag = None;
        s.from = s.pos;
        s.target = edge(chat);
        s.snap = Some(0.);
        drop(s);
        self.wake();
    }
    fn wake(&self) {
        let Some(a) = self.area.upgrade() else { return };
        let mut s = self.slide.borrow_mut();
        if !a.is_mapped() || !a.settings().is_gtk_enable_animations() {
            s.pos = s.target;
            s.snap = None;
            a.queue_draw();
            return;
        }
        if s.ticking {
            return;
        }
        s.ticking = true;
        s.last = 0;
        let slide = self.slide.clone();
        a.add_tick_callback(move |w, clock| {
            let mut s = slide.borrow_mut();
            let now = clock.frame_time();
            let dt = if s.last == 0 {
                1. / 90.
            } else {
                ((now - s.last) as f64 / 1e6).clamp(0., 0.055)
            };
            s.last = now;
            s.ticking = s.step(dt);
            w.queue_draw();
            if s.ticking {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }
}
fn shape(cr: &Context, x: f64, w: f64, h: f64) {
    cr.move_to(x, 0.);
    cr.line_to(x + w - 7., 0.);
    cr.line_to(x + w, 7.);
    cr.line_to(x + w, h);
    cr.line_to(x + 7., h);
    cr.line_to(x, h - 7.);
    cr.close_path();
}
fn captions(cr: &Context, half: f64, h: f64) {
    let _ = cr.save();
    cr.select_font_face("IBM Plex Mono", FontSlant::Normal, FontWeight::Bold);
    cr.set_font_size(14.);
    for (chat, name) in [(false, "Codex"), (true, "ChatGPT")] {
        let width = cr.text_extents(name).map(|t| t.x_advance()).unwrap_or(56.);
        let x = (half * (0.5 + edge(chat)) - (width + 22.) / 2.).round();
        crate::icons::product_at(cr, chat, x, (h * 0.5 - 8.).round());
        cr.set_antialias(Antialias::Gray);
        cr.move_to(x + 22., (h * 0.5 + 5.).round());
        let _ = cr.show_text(name);
    }
    let _ = cr.restore();
}
fn draw(cr: &Context, w: f64, h: f64, s: &Slide, highlight: bool) {
    let half = (w / 2.).round();
    let x = (s.pos * (w - half)).round();
    cr.set_antialias(Antialias::None);
    shape(cr, 0., w, h);
    cr.clip();
    cr.set_source_rgb(0.035, 0.173, 0.102);
    let _ = cr.paint();
    cr.set_source_rgb(0.28, 0.59, 0.34);
    cr.set_line_width(2.);
    shape(cr, 0., w, h);
    let _ = cr.stroke();
    for i in 0..10 {
        let x = half - 14. + 3. * i as f64;
        cr.rectangle(x, 2., 1., 2.);
        cr.rectangle(x, h - 4., 1., 2.);
    }
    let _ = cr.fill();
    if highlight {
        cr.set_source_rgb(0.96, 0.95, 0.85)
    } else {
        cr.set_source_rgb(0.74, 0.87, 0.74)
    }
    captions(cr, half, h);
    let _ = cr.save();
    shape(cr, x, half, h);
    cr.clip();
    cr.set_source_rgb(0.526, 0.933, 0.463);
    let _ = cr.paint();
    cr.set_source_rgb(0.34, 0.70, 0.34);
    for side in [x + 3., x + half - 10.] {
        for y in (4..h as i32 - 2).step_by(4) {
            cr.rectangle(side + (y % 8) as f64 / 2., y as f64, 2., 2.);
        }
    }
    cr.rectangle(x, h - 2., half, 2.);
    let _ = cr.fill();
    cr.set_source_rgb(0.012, 0.11, 0.063);
    captions(cr, half, h);
    let _ = cr.restore();
    // Little chips scatter inward from the struck end, then fall under gravity.
    if let Some(t) = s.snap
        && t >= HIT
        && (s.target - s.from).abs() > 0.08
    {
        let u = (t - HIT) / (REST - HIT);
        for i in 0..14 {
            let dx = 3. + u * (12. + (i * 23 % 59) as f64);
            let y = h - 5. - u * (39. + (i * 17 % 84) as f64) + 82. * u * u;
            let x = if s.target > 0.5 { w - dx } else { dx };
            let size = if i % 3 == 0 { 3. } else { 2. };
            cr.set_source_rgba(0.99, 0.98, 0.81, 1. - u);
            cr.rectangle(x.round(), y.round(), size, size);
            let _ = cr.fill();
        }
    }
}

pub(super) fn switcher(tx: &Sender) -> (gtk::Overlay, gtk::ToggleButton, gtk::ToggleButton) {
    let root = gtk::Overlay::new();
    root.set_halign(gtk::Align::Start);
    root.set_margin_top(2);
    root.set_margin_bottom(2);
    let row = gtk::Box::new(H, 0);
    row.set_homogeneous(true);
    row.set_size_request((TRAVEL * 2.) as i32, 34);
    row.add_css_class("product-lever");
    let code = gtk::ToggleButton::new();
    let chat = gtk::ToggleButton::new();
    chat.set_group(Some(&code));
    code.set_active(true);
    for (b, name) in [(&code, "Codex"), (&chat, "ChatGPT")] {
        b.update_property(&[gtk::accessible::Property::Label(name)]);
        b.set_hexpand(true);
        row.append(b);
    }
    root.set_child(Some(&row));
    let area = gtk::DrawingArea::new();
    area.set_can_target(false);
    root.add_overlay(&area);
    let slide = Rc::new(RefCell::new(Slide::default()));
    let motion = Motion {
        area: area.downgrade(),
        slide: slide.clone(),
    };
    let weak = row.downgrade();
    area.set_draw_func(move |_, cr, w, h| {
        let hot = weak.upgrade().is_some_and(|row| {
            row.state_flags()
                .intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUS_WITHIN)
        });
        draw(cr, w as f64, h as f64, &slide.borrow(), hot);
    });
    let weak = area.downgrade();
    row.connect_state_flags_changed(move |row, _| {
        if let Some(a) = weak.upgrade() {
            a.set_opacity(if row.is_sensitive() { 1. } else { 0.55 });
            a.queue_draw()
        }
    });
    let sender = tx.clone();
    let m = motion.clone();
    chat.connect_toggled(move |b| {
        m.settle(b.is_active());
        emit(&sender, Event::Chat(Input::Switch(b.is_active())));
    });
    let gesture = gtk::GestureDrag::new();
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let m = motion.clone();
    let current = chat.downgrade();
    gesture.connect_drag_begin(move |g, x, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        let mut s = m.slide.borrow_mut();
        s.drag = Some((x, current.upgrade().is_some_and(|b| b.is_active())));
        s.snap = None;
        s.target = s.pos;
    });
    let m = motion.clone();
    gesture.connect_drag_update(move |_, dx, _| {
        let mut s = m.slide.borrow_mut();
        if let Some((origin, _)) = s.drag {
            s.target = ((origin + dx) / TRAVEL - 0.5).clamp(0.03, 0.97);
            drop(s);
            m.wake();
        }
    });
    let m = motion.clone();
    let buttons = (code.downgrade(), chat.downgrade());
    gesture.connect_drag_end(move |_, dx, _| {
        let drag = m.slide.borrow_mut().drag.take();
        if let Some((origin, old)) = drag {
            let new = release(origin, dx, TRAVEL, old);
            if let Some(b) = if new {
                buttons.1.upgrade()
            } else {
                buttons.0.upgrade()
            } {
                if b.is_active() {
                    m.settle(new)
                } else {
                    b.set_active(true)
                }
            }
        }
    });
    gesture.connect_cancel(move |_, _| {
        let drag = motion.slide.borrow_mut().drag.take();
        if let Some((_, old)) = drag {
            motion.settle(old)
        }
    });
    row.add_controller(gesture);
    (root, code, chat)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_short_pull_and_crossing_either_way() {
        assert!(release(175., 0., 111., false));
        assert!(!release(23., 0., 111., true));
        assert!(!release(56., 55., 111., false));
        assert!(release(166., -55., 111., true));
        assert!(release(56., 70., 111., false));
        assert!(!release(166., -75., 111., true));
    }
    #[test]
    fn drag_lags_but_snap_finishes_and_stops_clock() {
        for hz in [30, 60, 144] {
            let mut s = Slide {
                drag: Some((45., false)),
                target: 1.,
                ..Default::default()
            };
            s.step(1. / hz as f64);
            assert!(s.pos > 0. && s.pos < 0.7);
            s.drag = None;
            s.snap = Some(0.);
            s.from = s.pos;
            for _ in 0..hz {
                s.step(1. / hz as f64);
                assert!((0.0..=1.0).contains(&s.pos));
            }
            assert_eq!(s.pos, 1.);
            assert!(s.snap.is_none());
        }
    }
}
