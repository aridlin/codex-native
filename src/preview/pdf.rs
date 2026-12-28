//! Shared controls for a single bounded image or PDF page. A PDF may get a
//! higher-resolution layer while magnified, without moving the base page.
use super::{H, Pane, click, icon};
mod detail;
mod text;
use gtk::{cairo, gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
pub(super) use text::{EDGE, Source, Version, highlight, index, rendered, reset_hit};

const MIN: f64 = 0.1;
const MAX: f64 = 2.5;
#[derive(Clone, Copy, Default, PartialEq)]
enum Zoom {
    #[default]
    Page,
    Width,
    Manual(f64),
}

impl Zoom {
    fn scale(self, (w, h): (i32, i32), (vw, vh): (i32, i32), quarter_turns: u8) -> f64 {
        let (w, h) = if quarter_turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        };
        let fit = f64::from(vw.max(1)) / f64::from(w);
        match self {
            Self::Page => fit.min(f64::from(vh.max(1)) / f64::from(h)),
            Self::Width => fit,
            Self::Manual(value) => value.clamp(MIN, MAX),
        }
        .min(MAX)
    }
}

fn target(raw: &str, count: u32) -> Option<u32> {
    raw.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=count).contains(n))
}

pub(super) struct Viewer {
    pub actions: super::image::Actions,
    pub pages: gtk::Box,
    pub tools: gtk::Box,
    pub find: gtk::Button,
    previous: gtk::Button,
    next: gtk::Button,
    number: gtk::Entry,
    count: gtk::Label,
    minus: gtk::Button,
    plus: gtk::Button,
    fit: gtk::Button,
    width: gtk::Button,
    actual: gtk::Button,
    original: Cell<Option<(u32, u32)>>,
    rotate: gtk::Button,
    viewport: gtk::Viewport,
    pub(super) area: gtk::DrawingArea,
    raster: RefCell<Option<cairo::ImageSurface>>,
    detail: detail::Layer,
    page: Cell<u32>,
    total: Cell<u32>,
    pub(super) rotation: Cell<u8>,
    zoom: Cell<Zoom>,
    pub(super) scale: Cell<f64>,
    document: RefCell<Option<text::Document>>,
    serial: Cell<u64>,
}

impl Viewer {
    pub fn new() -> Self {
        let pages = gtk::Box::new(H, 3);
        pages.add_css_class("pdf");
        let previous = icon("go-previous-symbolic", "Previous page · Page Up");
        let next = icon("go-next-symbolic", "Next page · Page Down");
        let number = gtk::Entry::new();
        number.set_max_length(10);
        number.set_width_chars(3);
        number.set_max_width_chars(6);
        number.set_input_purpose(gtk::InputPurpose::Digits);
        number.set_tooltip_text(Some("Page number · Ctrl L, then Enter"));
        gtk::prelude::EditableExt::set_alignment(&number, 0.5);
        let count = gtk::Label::new(None);
        let find = icon("edit-find-symbolic", "Find text in PDF · Ctrl F");
        pages.append(&find);
        pages.append(&previous);
        pages.append(&number);
        pages.append(&count);
        pages.append(&next);
        let tools = gtk::Box::new(H, 3);
        tools.add_css_class("pdf");
        let minus = icon("zoom-out-symbolic", "Zoom out · −");
        let plus = icon("zoom-in-symbolic", "Zoom in · +");
        let fit = gtk::Button::with_label("Fit page");
        fit.set_tooltip_text(Some("Fit page · 0"));
        let width = gtk::Button::with_label("Fit width");
        width.set_tooltip_text(Some("Fit width · W"));
        let actual = gtk::Button::with_label("1∶1");
        actual.set_tooltip_text(Some("One preview pixel per logical pixel · 1"));
        let rotate = icon("view-refresh-symbolic", "Rotate clockwise · R");
        for button in [&minus, &plus, &fit, &width, &actual, &rotate] {
            tools.append(button);
        }
        let area = gtk::DrawingArea::new();
        area.set_focusable(true);
        area.set_hexpand(true);
        area.set_vexpand(true);
        let viewport = gtk::Viewport::default();
        viewport.set_scroll_to_focus(false);
        viewport.set_child(Some(&area));
        pages.set_visible(false);
        tools.set_visible(false);
        Self {
            actions: super::image::Actions::new(),
            pages,
            tools,
            find,
            previous,
            next,
            number,
            count,
            minus,
            plus,
            fit,
            width,
            actual,
            original: Cell::new(None),
            rotate,
            viewport,
            area,
            raster: RefCell::default(),
            detail: detail::Layer::default(),
            page: Cell::new(1),
            total: Cell::new(0),
            rotation: Cell::new(0),
            zoom: Cell::default(),
            scale: Cell::new(1.0),
            document: RefCell::default(),
            serial: Cell::new(0),
        }
    }

    pub fn clear(&self) {
        self.actions.clear();
        self.serial.set(self.serial.get().wrapping_add(1));
        self.document.take();
        self.pages.set_visible(false);
        self.pages.set_sensitive(true);
        self.tools.set_visible(false);
        self.raster.take();
        self.detail.clear();
        self.original.set(None);
        self.zoom.set(Zoom::Page);
        self.rotation.set(0);
        self.total.set(0);
    }

    pub fn request(&self, page: u32) -> bool {
        if page == self.page.get()
            || !(1..=self.total.get()).contains(&page)
            || !self.pages.is_sensitive()
        {
            return false;
        }
        if self.pages.focus_child().is_some() {
            self.area.grab_focus();
        }
        self.pages.set_sensitive(false);
        true
    }

    fn draw(&self, cr: &cairo::Context, width: i32, height: i32) {
        let raster = self.raster.borrow();
        let Some(image) = raster.as_ref() else { return };
        let frame = super::image::Frame::new(
            image,
            (width, height),
            self.scale.get(),
            self.rotation.get(),
        );
        let _ = cr.save();
        frame.transform(cr);
        let detail = self.detail.surface.borrow();
        if cr
            .set_source_surface(detail.as_ref().unwrap_or(image), 0.0, 0.0)
            .is_ok()
        {
            let filter = if self.original.get().is_some() && self.scale.get() >= 1. {
                cairo::Filter::Nearest
            } else {
                cairo::Filter::Good
            };
            cr.source().set_filter(filter);
            let _ = cr.paint();
            text::draw(self, cr);
        }
        let _ = cr.restore();
        self.actions.region.draw(cr, frame);
    }
}

pub(super) fn layout(s: &Pane) {
    let v = &s.pdf;
    let raster = v.raster.borrow();
    let Some(image) = raster.as_ref() else { return };
    let viewport = (
        s.scroll.hadjustment().page_size() as i32,
        s.scroll.vadjustment().page_size() as i32,
    );
    let dimensions = (image.width(), image.height());
    let rotation = v.rotation.get();
    let scale = v.zoom.get().scale(dimensions, viewport, rotation);
    v.scale.set(scale);
    let (w, h) = if rotation % 2 == 1 {
        (dimensions.1, dimensions.0)
    } else {
        dimensions
    };
    v.area
        .set_content_width((f64::from(w) * scale).round() as i32);
    v.area
        .set_content_height((f64::from(h) * scale).round() as i32);
    v.area.queue_draw();
    v.plus.set_sensitive(scale < MAX);
    v.minus.set_sensitive(scale > MIN);
    let overflow =
        w as f64 * scale > viewport.0 as f64 + 0.5 || h as f64 * scale > viewport.1 as f64 + 0.5;
    v.area.set_cursor_from_name(if v.actions.region.active() {
        Some("crosshair")
    } else {
        overflow.then_some("grab")
    });
    for (mode, b) in [
        (Zoom::Page, &v.fit),
        (Zoom::Width, &v.width),
        (Zoom::Manual(1.), &v.actual),
    ] {
        if mode == v.zoom.get() {
            b.add_css_class("active");
        } else {
            b.remove_css_class("active");
        }
    }
    let degrees = u16::from(rotation) * 90;
    let zoom = format!("{:.0}% · {degrees}°", scale * 100.0);
    if let Some((ow, oh)) = v.original.get() {
        let (pw, ph) = dimensions;
        if v.actions.region.active() {
            v.actions.region.status(s);
        } else if dimensions == (ow as i32, oh as i32) {
            s.status(&format!("{pw} × {ph} px · {zoom}"));
        } else {
            s.status(&format!("Preview {pw} × {ph} · {zoom}"));
            s.info.set_tooltip_text(Some(&format!(
                "Original {ow} × {oh} px\nPreview {pw} × {ph} px · {zoom}"
            )));
        }
    } else {
        s.status(&format!("PDF · {zoom}"));
        text::center(s);
        detail::update(s, dimensions);
    }
}

struct Pixels {
    w: i32,
    h: i32,
    buffer: Vec<u8>,
}

fn decode(bytes: Vec<u8>, edge: i32) -> Result<Pixels, &'static str> {
    let error = "Could not display this page.";
    let image = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).map_err(|_| error)?;
    let (w, h) = (image.width(), image.height());
    // Poppler rounds the scaled dimensions up to the next whole pixel.
    if !(1..=edge + 1).contains(&w) || !(1..=edge + 1).contains(&h) {
        return Err(error);
    }
    let mut buffer = vec![0u8; (4 * w * h) as usize];
    image.download(&mut buffer, (4 * w) as usize);
    Ok(Pixels { w, h, buffer })
}

impl Pixels {
    fn surface(self) -> Result<cairo::ImageSurface, &'static str> {
        let Self { w, h, buffer } = self;
        cairo::ImageSurface::create_for_data(buffer, cairo::Format::ARgb32, w, h, 4 * w)
            .map_err(|_| "Could not display this page.")
    }
}

pub(super) fn show(
    s: &Pane,
    bytes: Vec<u8>,
    page: u32,
    total: u32,
    source: Source,
) -> Result<(), &'static str> {
    let surface = decode(bytes, EDGE)?.surface()?;
    let v = &s.pdf;
    text::accept(v, source)?;
    v.page.set(page);
    v.total.set(total);
    v.number.set_text(&page.to_string());
    v.count.set_text(&format!("/ {total}"));
    v.previous.set_sensitive(page > 1);
    v.next.set_sensitive(page < total);
    display(s, surface, None);
    Ok(())
}

pub(super) fn show_image(
    s: &Pane,
    image: super::image::Raster,
    source: super::image::Original,
) -> Result<(), &'static str> {
    let surface = cairo::ImageSurface::create_for_data(
        image.pixels,
        cairo::Format::ARgb32,
        image.width,
        image.height,
        4 * image.width,
    )
    .map_err(|_| "Could not display this image.")?;
    s.pdf.actions.show(source, surface.clone(), image.original);
    display(s, surface, Some(image.original));
    Ok(())
}

fn display(s: &Pane, surface: cairo::ImageSurface, original: Option<(u32, u32)>) {
    let v = &s.pdf;
    v.detail.clear();
    v.raster.replace(Some(surface));
    v.original.set(original);
    v.fit.set_label(if original.is_some() {
        "Fit"
    } else {
        "Fit page"
    });
    v.width.set_label(if original.is_some() {
        "Width"
    } else {
        "Fit width"
    });
    v.fit.set_tooltip_text(Some(if original.is_some() {
        "Fit image · 0"
    } else {
        "Fit page · 0"
    }));
    v.actual.set_visible(original.is_some());
    v.tools.set_visible(true);
    v.pages.set_visible(original.is_none());
    if v.viewport.parent().is_none() {
        let move_focus = s.editor.is_focus();
        s.scroll.set_child(Some(&v.viewport));
        if move_focus {
            v.area.grab_focus();
        }
    }
    s.scroll.hadjustment().set_value(0.0);
    s.scroll.vadjustment().set_value(0.0);
    layout(s);
}

pub(super) fn connect(s: &Pane) {
    let v = &s.pdf;
    super::image::connect(s);
    let weak = Rc::downgrade(s);
    v.area.connect_scale_factor_notify(move |_| {
        if let Some(s) = weak.upgrade()
            && let Some(page) = s.pdf.raster.borrow().as_ref()
        {
            detail::update(&s, (page.width(), page.height()));
        }
    });
    let weak = Rc::downgrade(s);
    v.area.set_draw_func(move |_, cr, w, h| {
        if let Some(s) = weak.upgrade() {
            s.pdf.draw(cr, w, h);
        }
    });
    // Recomputing minimum size inside GtkViewport's allocation can leave it
    // blank when the window crosses the compact layout breakpoint.
    let pending = Rc::new(Cell::new(false));
    for adjustment in [s.scroll.hadjustment(), s.scroll.vadjustment()] {
        let weak = Rc::downgrade(s);
        adjustment.connect_upper_notify(move |_| {
            if let Some(s) = weak.upgrade() {
                text::center(&s);
            }
        });
        let weak = Rc::downgrade(s);
        let pending = pending.clone();
        adjustment.connect_page_size_notify(move |_| {
            if pending.replace(true) {
                return;
            }
            let pending = pending.clone();
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                pending.set(false);
                if let Some(s) = weak.upgrade() {
                    layout(&s);
                }
            });
        });
    }
    let drag = gtk::GestureDrag::new();
    let origin = Rc::new(Cell::new(None));
    let start = origin.clone();
    let weak = Rc::downgrade(s);
    drag.connect_drag_begin(move |_, x, y| {
        if let Some(s) = weak.upgrade() {
            s.pdf.area.grab_focus();
            if s.pdf.actions.region.active() {
                s.pdf.actions.region.begin(&s, x, y);
                start.set(None);
                return;
            }
            start.set(Some((
                s.scroll.hadjustment().value(),
                s.scroll.vadjustment().value(),
            )));
        }
    });
    let weak = Rc::downgrade(s);
    drag.connect_drag_update(move |drag, x, y| {
        if let Some(s) = weak.upgrade() {
            if let Some((left, top)) = origin.get() {
                s.scroll.hadjustment().set_value(left - x);
                s.scroll.vadjustment().set_value(top - y);
            } else if let Some((x0, y0)) = drag.start_point() {
                s.pdf.actions.region.update(&s, x0 + x, y0 + y);
            }
        }
    });
    // Measure against the stationary viewport. The page itself moves under
    // the pointer as the adjustments change.
    v.viewport.add_controller(drag);
    for (b, mode) in [
        (&v.fit, Zoom::Page),
        (&v.width, Zoom::Width),
        (&v.actual, Zoom::Manual(1.)),
    ] {
        click(s, b, move |s| {
            s.pdf.zoom.set(mode);
            layout(s);
        });
    }
    for (b, factor) in [(&v.minus, 0.8), (&v.plus, 1.25)] {
        click(s, b, move |s| {
            s.pdf
                .zoom
                .set(Zoom::Manual((s.pdf.scale.get() * factor).clamp(MIN, MAX)));
            layout(s);
        });
    }
    click(s, &v.rotate, |s| {
        s.pdf.actions.region.turn(s);
        s.pdf.rotation.set((s.pdf.rotation.get() + 1) % 4);
        layout(s);
    });
    click(s, &v.previous, |s| {
        s.render(Some(s.pdf.page.get().saturating_sub(1)), 0)
    });
    click(s, &v.next, |s| {
        s.render(Some(s.pdf.page.get().saturating_add(1)), 0)
    });
    let weak = Rc::downgrade(s);
    v.number.connect_activate(move |entry| {
        let Some(s) = weak.upgrade() else { return };
        let count = s.pdf.total.get();
        if let Some(page) = target(&entry.text(), count) {
            s.pdf.area.grab_focus();
            s.render(Some(page), 0);
        } else {
            s.status(&format!("Choose 1–{count}"));
            entry.select_region(0, -1);
        }
    });
    let focus = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(s);
    focus.connect_leave(move |_| {
        if let Some(s) = weak.upgrade() {
            s.pdf.number.set_text(&s.pdf.page.get().to_string());
            layout(&s);
        }
    });
    v.number.add_controller(focus);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(s);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let pass = glib::Propagation::Proceed;
        let Some(s) = weak.upgrade() else { return pass };
        let v = &s.pdf;
        if !v.tools.is_mapped()
            || !(v.area.has_focus()
                || v.tools.focus_child().is_some()
                || v.actions.row.focus_child().is_some()
                || v.pages.focus_child().is_some())
            || mods.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK)
        {
            return pass;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let pdf = v.original.get().is_none();
        if !pdf && !ctrl && v.actions.region.key(&s, key, mods) {
            return glib::Propagation::Stop;
        }
        let typing = pdf && v.number.focus_child().is_some();
        let button = match key {
            gdk::Key::c if ctrl && !pdf => &v.actions.copy,
            gdk::Key::s if ctrl && !pdf => &v.actions.save,
            gdk::Key::l if ctrl && pdf => {
                v.number.grab_focus();
                v.number.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            gdk::Key::Escape if typing => {
                v.area.grab_focus();
                return glib::Propagation::Stop;
            }
            _ if typing => return pass,
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => &v.plus,
            gdk::Key::minus | gdk::Key::KP_Subtract => &v.minus,
            gdk::Key::_0 | gdk::Key::KP_0 => &v.fit,
            gdk::Key::_1 | gdk::Key::KP_1 if !ctrl && !pdf => &v.actual,
            gdk::Key::r if !ctrl => &v.rotate,
            gdk::Key::w if !ctrl => &v.width,
            gdk::Key::Page_Up if pdf => &v.previous,
            gdk::Key::Page_Down if pdf => &v.next,
            gdk::Key::Home | gdk::Key::End if pdf => {
                s.render(
                    Some(if key == gdk::Key::Home {
                        1
                    } else {
                        v.total.get()
                    }),
                    0,
                );
                return glib::Propagation::Stop;
            }
            _ => return pass,
        };
        if button.is_sensitive() {
            button.emit_clicked();
        }
        glib::Propagation::Stop
    });
    s.root.add_controller(keys);
}

pub(super) fn focus(s: &Pane) {
    s.pdf.area.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_uses_page_orientation_and_viewport() {
        let paper = (960, 1440);
        let panel = (480, 480);
        assert_eq!(Zoom::Page.scale(paper, panel, 0), 1. / 3.);
        assert_eq!(Zoom::Width.scale(paper, panel, 0), 0.5);
        assert_eq!(Zoom::Width.scale(paper, panel, 1), 1. / 3.);
        assert_eq!(Zoom::Page.scale(paper, (720, 480), 3), 0.5);
        assert_eq!(Zoom::Width.scale(paper, (720, 480), 2), 0.75);
    }
    #[test]
    fn zoom_has_bounded_surface_dimensions() {
        assert_eq!(Zoom::Width.scale((1, 1440), (640, 480), 0), MAX);
        assert_eq!(Zoom::Manual(4.).scale((1440, 1), (640, 480), 3), MAX);
        assert_eq!(Zoom::Manual(0.).scale((1440, 1), (640, 480), 3), MIN);
    }
    #[test]
    fn jump_rejects_pages_out_of_range() {
        assert_eq!(target(" 004 ", 4), Some(4));
        for raw in ["0", "-1", "1.5", "9", "4294967296", ""] {
            assert_eq!(target(raw, 4), None);
        }
    }
}
