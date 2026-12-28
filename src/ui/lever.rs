//! The toggle buttons remain the keyboard, accessibility and draft owners.
//! Crossing the center commits while held. Release alone handles clicks and short pulls.
use super::*;
use gtk::cairo::{Antialias, Context, FontSlant, FontWeight};
use std::cell::RefCell;

const TRAVEL: f64 = 111.;
const HIT: f64 = 0.132;
const REST: f64 = HIT + 0.32;
#[derive(Default)]
struct Slide {
    pos: f64,
    from: f64,
    target: f64,
    drag: Option<Pull>,
    snap: Option<f64>,
    last: i64,
    ticking: bool,
}
fn edge(chat: bool) -> f64 {
    if chat { 1. } else { 0. }
}
struct Pull {
    x: f64,
    right: bool,
    moved: bool,
    latched: bool,
}
impl Pull {
    fn new(x: f64, right: bool) -> Self {
        Self {
            x,
            right,
            moved: false,
            latched: false,
        }
    }
    fn update(&mut self, dx: f64) -> Option<bool> {
        if dx.abs() < 5. && !self.moved {
            return None;
        }
        self.moved = true;
        let x = self.x + dx;
        // Two separate thresholds avoid chatter when the mouse pauses at the crest.
        if (!self.right && x > TRAVEL * 1.065) || (self.right && x < TRAVEL * 0.935) {
            self.right = !self.right;
            self.latched = true;
            return Some(self.right);
        }
        None
    }
    fn resisted(&self, dx: f64) -> f64 {
        let grip = ((self.x + dx) / TRAVEL - 0.5).clamp(0., 1.);
        let travel = if self.right { 1. - grip } else { grip };
        let pull = travel * (1. - 0.50 * travel);
        if self.right { 1. - pull } else { pull }
    }
}
impl Slide {
    fn step(&mut self, dt: f64) -> bool {
        if self.drag.as_ref().is_some_and(|p| !p.latched) {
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
        s.drag = Some(Pull::new(
            x,
            current.upgrade().is_some_and(|b| b.is_active()),
        ));
        s.snap = None;
        s.target = s.pos;
    });
    let buttons = (code.downgrade(), chat.downgrade());
    let choose = Rc::new(move |right: bool| {
        if let Some(b) = if right {
            buttons.1.upgrade()
        } else {
            buttons.0.upgrade()
        } {
            b.set_active(true)
        }
    });
    let m = motion.clone();
    let snap = choose.clone();
    gesture.connect_drag_update(move |_, dx, _| {
        let mut s = m.slide.borrow_mut();
        let Some(pull) = s.drag.as_mut() else { return };
        if let Some(right) = pull.update(dx) {
            drop(s);
            snap(right);
        } else if pull.moved && !pull.latched {
            s.target = pull.resisted(dx);
            drop(s);
            m.wake();
        }
    });
    let m = motion.clone();
    gesture.connect_drag_end(move |_, dx, _| {
        let drag = m.slide.borrow_mut().drag.take();
        if let Some(mut pull) = drag {
            if let Some(right) = pull.update(dx) {
                choose(right)
            } else if !pull.moved {
                choose(!pull.right)
            } else if !pull.latched {
                m.settle(pull.right)
            }
        }
    });
    gesture.connect_cancel(move |_, _| {
        let drag = motion.slide.borrow_mut().drag.take();
        if let Some(pull) = drag
            && !pull.latched
        {
            motion.settle(pull.right)
        }
    });
    row.add_controller(gesture);
    (root, code, chat)
}

/// Sweep a dotted shutter across the actual editor. No draft snapshots are
/// retained, and the layer can never intercept a click or a keystroke.
pub(super) fn transition(shell: &gtk::Overlay, chat: bool) {
    if let Some(old) = shell.last_child()
        && old.widget_name() == "product-wipe"
    {
        shell.remove_overlay(&old);
    }
    if !shell.settings().is_gtk_enable_animations() {
        return;
    }
    let wipe = gtk::DrawingArea::new();
    wipe.set_widget_name("product-wipe");
    wipe.set_can_target(false);
    wipe.set_focusable(false);
    shell.add_overlay(&wipe);
    let elapsed = Rc::new(Cell::new(0.0_f64));
    let time = elapsed.clone();
    wipe.set_draw_func(move |_, c, w, h| {
        let p = time.get();
        let k = 1. - (1. - p).powf(2.4);
        let width = w as f64;
        let height = h as f64;
        let rim = (width + height * 0.42 + 72.) * k - height * 0.42 - 32.;
        if !chat {
            c.translate(width, 0.);
            c.scale(-1., 1.)
        }
        c.set_antialias(Antialias::None);
        c.set_source_rgba(0.014, 0.11, 0.065, 0.97);
        c.move_to(rim + 6., 0.);
        c.line_to(width + height, 0.);
        c.line_to(width + height, height);
        c.line_to(rim + height * 0.42 + 6., height);
        c.close_path();
        let _ = c.fill();
        c.set_source_rgba(0.526, 0.933, 0.463, 1. - p * p);
        for y in (0..h).step_by(4) {
            let x = (rim + y as f64 * 0.42).round();
            c.rectangle(x, y as f64, 3., 4.);
            for i in 1..13 {
                let size = if i < 4 {
                    3.
                } else if i < 9 {
                    2.
                } else {
                    1.
                };
                if (y / 4 + 3 * i) % 12 < 13 - i {
                    c.rectangle(x - (i * 4) as f64, y as f64, size, size);
                }
            }
        }
        let _ = c.fill();
    });
    let parent = shell.downgrade();
    let start = Cell::new(None);
    wipe.add_tick_callback(move |w, clock| {
        let now = clock.frame_time();
        let t = (now - start.get().unwrap_or(now)) as f64 / 245_000.;
        if start.get().is_none() {
            start.set(Some(now))
        }
        if t >= 1. {
            if let Some(shell) = parent.upgrade()
                && w.parent().is_some()
            {
                shell.remove_overlay(w)
            }
            return glib::ControlFlow::Break;
        }
        elapsed.set(t);
        w.queue_draw();
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_short_pull_and_crossing_either_way() {
        let mut pull = Pull::new(56., false);
        assert!(pull.update(2.).is_none() && !pull.moved);
        assert_eq!(pull.update(55.), None);
        assert!(pull.resisted(55.) < 0.4);
        assert_eq!(pull.update(64.), Some(true));
        assert_eq!(pull.update(85.), None);
        assert_eq!(pull.update(55.), None);
        assert_eq!(pull.update(42.), Some(false));
        assert_eq!(pull.update(0.), None);
        assert!(pull.moved && pull.latched);
    }
    #[test]
    fn drag_lags_but_snap_finishes_and_stops_clock() {
        for hz in [30, 60, 144] {
            let mut s = Slide {
                drag: Some(Pull::new(45., false)),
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
