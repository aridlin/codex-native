//! A single optional high-resolution layer for the visible PDF page. The
//! 1440px page remains the coordinate system for layout, rotation and search.
use super::{EDGE, Pane, decode};
use gtk::{cairo, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Copy, PartialEq)]
struct Job {
    serial: u64,
    page: u32,
    edge: i32,
}

#[derive(Default)]
pub(super) struct Layer {
    pub surface: RefCell<Option<cairo::ImageSurface>>,
    wanted: Cell<Option<Job>>,
    busy: Cell<bool>,
}

impl Layer {
    pub fn clear(&self) {
        self.surface.take();
        self.wanted.set(None);
    }
}

// Render once per magnified page, even through a burst of zoom commands.
// Cover 250% zoom on standard paper and limit square pages to ~9 MP.
fn edge((w, h): (i32, i32), scale: f64, density: i32) -> Option<i32> {
    if scale * f64::from(density) <= 1. {
        return None;
    }
    let aspect = f64::from(w.max(h)) / f64::from(w.min(h));
    Some((3_000. * aspect.sqrt()).min(f64::from(EDGE) * super::MAX) as i32)
}

pub(super) fn update(s: &Pane, dimensions: (i32, i32)) {
    let v = &s.pdf;
    if v.original.get().is_some() {
        return;
    }
    let layer = &v.detail;
    let Some(edge) = edge(dimensions, v.scale.get(), v.area.scale_factor()) else {
        layer.clear();
        return;
    };
    let job = Job {
        serial: v.serial.get(),
        page: v.page.get(),
        edge,
    };
    if layer.wanted.replace(Some(job)) == Some(job) || layer.busy.replace(true) {
        return;
    }
    let weak = Rc::downgrade(s);
    glib::MainContext::default().spawn_local(async move {
        loop {
            // Only start Poppler when the page is still zoomed in after the
            // initial gesture. At most one detail worker runs per preview.
            glib::timeout_future(Duration::from_millis(160)).await;
            let (job, source) = {
                let Some(s) = weak.upgrade() else { return };
                let layer = &s.pdf.detail;
                let doc = s.pdf.document.borrow();
                let (Some(job), Some(doc)) = (layer.wanted.get(), doc.as_ref()) else {
                    layer.busy.set(false);
                    return;
                };
                (job, doc.source.clone())
            };
            let pixels = gio::spawn_blocking(move || {
                let data = source.lock().ok()?.render(job.page, job.edge)?;
                decode(data, job.edge).ok()
            })
            .await
            .ok()
            .flatten();
            let Some(s) = weak.upgrade() else { return };
            let layer = &s.pdf.detail;
            if layer.wanted.get() != Some(job) {
                continue;
            }
            layer.busy.set(false);
            // Conversion failure leaves the existing page usable. Never
            // reset the scroll position or selection when swapping layers.
            if let Some(surface) = pixels.and_then(|p| p.surface().ok()) {
                let ratio = f64::from(job.edge) / f64::from(EDGE);
                surface.set_device_scale(ratio, ratio);
                layer.surface.replace(Some(surface));
                s.pdf.area.queue_draw();
            }
            return;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_only_when_zoom_or_display_would_stretch_pixels() {
        let paper = (960, EDGE);
        assert_eq!(edge(paper, 1., 1), None);
        assert_eq!(edge(paper, 0.5, 2), None);
        assert_eq!(edge(paper, 1.1, 1), Some(3600));
        assert_eq!(edge(paper, 0.6, 2), Some(3600));
    }

    #[test]
    fn high_density_raster_is_bounded_even_for_square_pages() {
        assert_eq!(edge((EDGE, EDGE), 2.5, 4), Some(3000));
        for side in 1..=EDGE {
            let e = edge((EDGE, side), 2.5, 4).unwrap();
            assert_eq!(edge((side, EDGE), 2.5, 4), Some(e));
            assert!((3000..=3600).contains(&e));
            assert!(i64::from(e).pow(2) * i64::from(side) <= 9_000_000 * i64::from(EDGE));
        }
    }
}
