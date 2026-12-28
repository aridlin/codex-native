//! Selection bounds are pixel edges in the oriented first frame. Zoom and
//! scroll affect pointer mapping and the overlay, never the clipboard bitmap.
use super::super::{Pane, pdf};
use gtk::{cairo, gdk, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy)]
pub(in crate::preview) struct Frame {
    x: f64,
    y: f64,
    w: i32,
    h: i32,
    scale: f64,
    rotation: u8,
}

impl Frame {
    pub fn new(
        image: &cairo::ImageSurface,
        (width, height): (i32, i32),
        scale: f64,
        rotation: u8,
    ) -> Self {
        let (w, h) = if rotation % 2 == 1 {
            (image.height(), image.width())
        } else {
            (image.width(), image.height())
        };
        // Snap the edge so odd-sized images stay sharp in even-sized viewports.
        let edge = |space, size| ((f64::from(space) - f64::from(size) * scale) * 0.5).round();
        Self {
            x: edge(width, w),
            y: edge(height, h),
            w,
            h,
            scale,
            rotation,
        }
    }

    pub fn transform(self, cr: &cairo::Context) {
        cr.translate(self.x, self.y);
        cr.scale(self.scale, self.scale);
        let (w, h) = (f64::from(self.w), f64::from(self.h));
        // Exact quarter-turns, including odd widths and heights.
        cr.transform(match self.rotation {
            1 => cairo::Matrix::new(0., 1., -1., 0., w, 0.),
            2 => cairo::Matrix::new(-1., 0., 0., -1., w, h),
            3 => cairo::Matrix::new(0., -1., 1., 0., 0., h),
            _ => cairo::Matrix::identity(),
        });
    }

    fn current(s: &Pane) -> Option<Self> {
        let v = &s.pdf;
        let current = v.actions.current.borrow();
        let (_, img) = current.as_ref()?;
        Some(Self::new(
            img,
            (v.area.width(), v.area.height()),
            v.scale.get(),
            v.rotation.get(),
        ))
    }

    fn point(self, x: f64, y: f64) -> (i32, i32) {
        let edge = |v: f64, origin: f64, limit: i32| {
            (((v - origin) / self.scale).round() as i32).clamp(0, limit)
        };
        (edge(x, self.x, self.w), edge(y, self.y, self.h))
    }

    fn pointer(self, s: &Pane, x: f64, y: f64) -> (i32, i32) {
        self.point(
            x + s.scroll.hadjustment().value(),
            y + s.scroll.vadjustment().value(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Rect {
    fn between((x, y): (i32, i32), (a, b): (i32, i32)) -> Option<Self> {
        (a != x && b != y).then_some(Self {
            x: x.min(a),
            y: y.min(b),
            w: (a - x).abs(),
            h: (b - y).abs(),
        })
    }

    fn turn(self, height: i32) -> Self {
        Self {
            x: height - self.y - self.h,
            y: self.x,
            w: self.h,
            h: self.w,
        }
    }

    fn adjust(&mut self, frame: Frame, dx: i32, dy: i32, resize: bool) {
        if resize {
            self.w = (self.w + dx).clamp(1, frame.w - self.x);
            self.h = (self.h + dy).clamp(1, frame.h - self.y);
        } else {
            self.x = (self.x + dx).clamp(0, frame.w - self.w);
            self.y = (self.y + dy).clamp(0, frame.h - self.h);
        }
    }

    fn crop(self, image: &cairo::ImageSurface, rotation: u8) -> Option<cairo::ImageSurface> {
        let frame = Frame::new(image, (0, 0), 1., rotation);
        if self.x < 0
            || self.y < 0
            || self.w <= 0
            || self.h <= 0
            || self.x + self.w > frame.w
            || self.y + self.h > frame.h
        {
            return None;
        }
        // Only allocate the destination. A 1:1 transform with nearest-neighbour
        // sampling avoids a second full-size rotated frame and any resampling.
        let part = cairo::ImageSurface::create(cairo::Format::ARgb32, self.w, self.h).ok()?;
        let cr = cairo::Context::new(&part).ok()?;
        cr.translate(-f64::from(self.x), -f64::from(self.y));
        Frame {
            x: 0.,
            y: 0.,
            ..frame
        }
        .transform(&cr);
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_surface(image, 0., 0.).ok()?;
        cr.source().set_filter(cairo::Filter::Nearest);
        cr.paint().ok()?;
        Some(part)
    }
}

pub(in crate::preview) struct Region {
    pub(super) button: gtk::ToggleButton,
    tip: RefCell<String>,
    anchor: Cell<Option<(i32, i32)>>,
    rect: Cell<Option<Rect>>,
}

impl Region {
    pub(super) fn new() -> Self {
        let button = gtk::ToggleButton::with_label("Region");
        button.add_css_class("image-region");
        button.set_tooltip_text(Some("Select a region · S\nDrag to select · Arrows to move · Shift arrows to resize\nCtrl C copies preview pixels as rotated · Esc clears"));
        Self {
            button,
            tip: RefCell::default(),
            anchor: Cell::default(),
            rect: Cell::default(),
        }
    }

    pub(super) fn clear(&self) {
        self.button.set_active(false);
        self.anchor.take();
        self.rect.take();
    }

    pub(super) fn set_tip(&self, tip: String, copy: &gtk::Button) {
        copy.set_tooltip_text(Some(&tip));
        copy.update_property(&[gtk::accessible::Property::Label("Copy image")]);
        self.tip.replace(tip);
    }

    pub fn active(&self) -> bool {
        self.button.is_active()
    }

    pub(super) fn connect(&self, s: &Pane) {
        let weak = Rc::downgrade(s);
        self.button.connect_toggled(move |b| {
            let Some(s) = weak.upgrade() else { return };
            let Some(frame) = Frame::current(&s) else {
                return;
            };
            let region = &s.pdf.actions.region;
            let copy = &s.pdf.actions.copy;
            region.anchor.take();
            region.rect.take();
            if b.is_active() {
                copy.update_property(&[gtk::accessible::Property::Label("Copy selected region")]);
                // A centered selection in the visible area for keyboard use.
                let (x, y) = frame.pointer(&s, 0., 0.);
                let (a, b) = frame.pointer(
                    &s,
                    s.scroll.hadjustment().page_size(),
                    s.scroll.vadjustment().page_size(),
                );
                let (dx, dy) = ((a - x) / 4, (b - y) / 4);
                region
                    .rect
                    .set(Rect::between((x + dx, y + dy), (a - dx, b - dy)));
            } else {
                copy.set_sensitive(true);
                copy.set_tooltip_text(Some(&region.tip.borrow()));
                copy.update_property(&[gtk::accessible::Property::Label("Copy image")]);
            }
            s.pdf.area.grab_focus();
            pdf::layout(&s);
        });
    }

    pub fn status(&self, s: &Pane) {
        let copy = &s.pdf.actions.copy;
        copy.set_sensitive(self.rect.get().is_some());
        if let Some(r) = self.rect.get() {
            let size = format!("{} × {} px", r.w, r.h);
            s.status(&format!("{size} · Ctrl C"));
            copy.set_tooltip_text(Some(&format!(
                "Copy region at {size} · Ctrl C\nPreview orientation · Esc clears"
            )));
        } else {
            s.status("Drag to select");
            copy.set_tooltip_text(Some("Select a region first"));
        }
    }

    fn change(&self, s: &Pane, rect: Option<Rect>) {
        if self.rect.replace(rect) != rect {
            self.status(s);
            s.pdf.area.queue_draw();
        }
    }

    pub fn begin(&self, s: &Pane, x: f64, y: f64) {
        if let Some(frame) = Frame::current(s) {
            self.anchor.set(Some(frame.pointer(s, x, y)));
            self.change(s, None);
        }
    }

    pub fn update(&self, s: &Pane, x: f64, y: f64) {
        if let Some(start) = self.anchor.get()
            && let Some(frame) = Frame::current(s)
        {
            self.change(s, Rect::between(start, frame.pointer(s, x, y)));
        }
    }

    pub fn turn(&self, s: &Pane) {
        self.anchor.take();
        if let Some(r) = self.rect.get()
            && let Some(frame) = Frame::current(s)
        {
            self.rect.set(Some(r.turn(frame.h)));
        }
    }

    pub fn key(&self, s: &Pane, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if key == gdk::Key::s {
            self.button.set_active(!self.active());
            return true;
        }
        if !self.active() {
            return false;
        }
        let (dx, dy) = match key {
            gdk::Key::Escape => {
                self.button.set_active(false);
                return true;
            }
            gdk::Key::Left => (-1, 0),
            gdk::Key::Right => (1, 0),
            gdk::Key::Up => (0, -1),
            gdk::Key::Down => (0, 1),
            _ => return false,
        };
        if let Some(frame) = Frame::current(s) {
            let (x, y) = self.anchor.get().unwrap_or_default();
            let mut r = self.rect.get().unwrap_or(Rect {
                x: x.min(frame.w - 1),
                y: y.min(frame.h - 1),
                w: 1,
                h: 1,
            });
            r.adjust(frame, dx, dy, mods.contains(gdk::ModifierType::SHIFT_MASK));
            self.change(s, Some(r));
        }
        true
    }

    pub(super) fn crop(
        &self,
        image: &cairo::ImageSurface,
        rotation: u8,
    ) -> Option<cairo::ImageSurface> {
        self.rect.get()?.crop(image, rotation)
    }

    pub fn draw(&self, cr: &cairo::Context, frame: Frame) {
        let Some(r) = self.rect.get() else { return };
        let (x, y, w, h) = (
            frame.x + f64::from(r.x) * frame.scale,
            frame.y + f64::from(r.y) * frame.scale,
            f64::from(r.w) * frame.scale,
            f64::from(r.h) * frame.scale,
        );
        let _ = cr.save();
        cr.rectangle(
            frame.x,
            frame.y,
            f64::from(frame.w) * frame.scale,
            f64::from(frame.h) * frame.scale,
        );
        cr.rectangle(x, y, w, h);
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.set_source_rgba(0.008, 0.075, 0.05, 0.58);
        let _ = cr.fill();
        cr.set_antialias(cairo::Antialias::None);
        cr.rectangle(x, y, w, h);
        cr.set_source_rgb(0.01, 0.11, 0.06);
        cr.set_line_width(3.);
        let _ = cr.stroke_preserve();
        cr.set_source_rgb(0.53, 0.94, 0.46);
        cr.set_dash(&[5., 3.], 0.);
        cr.set_line_width(1.);
        let _ = cr.stroke();
        for px in [x, x + w] {
            for py in [y, y + h] {
                cr.rectangle(px - 2., py - 2., 5., 5.);
            }
        }
        let _ = cr.fill();
        let _ = cr.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> cairo::ImageSurface {
        let px: Vec<u8> = (1..=15)
            .flat_map(|i| (0x80200000u32 + i).to_ne_bytes())
            .collect();
        cairo::ImageSurface::create_for_data(px, cairo::Format::ARgb32, 5, 3, 20).unwrap()
    }
    #[test]
    fn crop_matches_first_frame_at_every_quarter_turn() {
        let src = source();
        let start = Rect::between((1, 1), (4, 3)).unwrap();
        let mut r = start;
        for (rotation, expected) in [
            [7, 8, 9, 12, 13, 14],
            [12, 7, 13, 8, 14, 9],
            [14, 13, 12, 9, 8, 7],
            [9, 14, 8, 13, 7, 12],
        ]
        .into_iter()
        .enumerate()
        {
            let part = r.crop(&src, rotation as u8).unwrap();
            assert_eq!((part.width(), part.height()), (r.w, r.h));
            let bytes: Vec<u8> = expected
                .into_iter()
                .flat_map(|i| (0x80200000u32 + i).to_ne_bytes())
                .collect();
            assert_eq!(part.take_data().unwrap().as_ref(), bytes);
            r = r.turn(if rotation % 2 == 0 { 3 } else { 5 });
        }
        assert_eq!(start, r);
    }

    #[test]
    fn clipped_drags_and_keyboard_adjustments_use_real_pixel_edges() {
        let src = source();
        let f = Frame::new(&src, (12, 10), 1.5, 1);
        assert_eq!((f.x, f.y), (4., 1.));
        assert_eq!(f.point(5.5, 5.5), (1, 3));
        let end = f.point(80., 40.);
        assert_eq!(end, (3, 5));
        assert_eq!(Rect::between((3, 4), end), None);
        let mut r = Rect::between(end, f.point(-12., 5.5)).unwrap();
        assert_eq!(
            r,
            Rect {
                x: 0,
                y: 3,
                w: 3,
                h: 2
            }
        );
        r.adjust(f, 1, 1, false);
        r.adjust(f, 1, 1, true);
        assert_eq!(
            r,
            Rect {
                x: 0,
                y: 3,
                w: 3,
                h: 2
            }
        );
        r.adjust(f, -2, -2, true);
        r.adjust(f, 1, -1, false);
        assert_eq!(
            r,
            Rect {
                x: 1,
                y: 2,
                w: 1,
                h: 1
            }
        );
        assert!(Rect { x: 3, ..r }.crop(&src, 1).is_none());
    }
}
