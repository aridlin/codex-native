//! Offline A4 transcript. The only input is the already redacted preview.
//! Text is shaped by Pango and sent as glyph runs to Cairo's PDF backend.
//! No HTML, URI resolution, file reads, printer service or temporary paths.
use gtk::{cairo, gio, pango, prelude::*};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const WIDTH: f64 = 595.28;
const HEIGHT: f64 = 841.89;
const MARGIN: f64 = 46.;
const BOTTOM: f64 = HEIGHT - 59.;
const MAX_PAGES: u32 = 1_000;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const TOO_LARGE: &str = "PDF too large. Save Markdown instead.";
const FAILED: &str = "Could not render PDF.";

pub(super) async fn render(
    window: &gtk::Window,
    text: String,
) -> Result<(Vec<u8>, u32), &'static str> {
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    let handler = window.connect_hide(move |_| signal.store(true, Ordering::Relaxed));
    let bytes = gio::spawn_blocking(move || document(&text, &stop)).await;
    window.disconnect(handler);
    bytes.map_err(|_| FAILED)?
}

fn document(text: &str, stop: &AtomicBool) -> Result<(Vec<u8>, u32), &'static str> {
    // Limit each individual shaping run, including long unbroken data URLs.
    if text.lines().any(|line| line.len() > 64 * 1024) {
        return Err(TOO_LARGE);
    }
    let mut output = Vec::new();
    let pages;
    {
        // SAFETY: output's address stays stable until all Cairo objects
        // have been dropped. The surface never escapes this worker.
        let surface = unsafe { native::surface(&mut output) }.map_err(|_| FAILED)?;
        let cr = cairo::Context::new(&surface).map_err(|_| FAILED)?;
        let layout = native::layout(&cr);
        layout.context().set_round_glyph_positions(false);
        layout.set_wrap(pango::WrapMode::WordChar);
        let mut sheet = Sheet {
            cr,
            layout,
            page: 0,
            top: 0.,
        };
        sheet.next_page()?;
        let mut fence = 0;
        for (index, line) in text.lines().enumerate() {
            if stop.load(Ordering::Relaxed) {
                return Err("Save cancelled");
            }
            if index == 0 {
                sheet.print(line.trim_start_matches("# "), Font::Title)?;
            } else if let Some((kind, content)) = classify(line, &mut fence) {
                sheet.print(content, kind)?;
            } else {
                sheet.top = (sheet.top + 4.).min(BOTTOM);
            }
        }
        sheet.cr.show_page().map_err(|_| FAILED)?;
        pages = sheet.page;
        drop(sheet);
        surface.finish();
        surface.status().map_err(|_| FAILED)?;
    }
    Ok((output, pages))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Font {
    Title,
    Heading,
    Body,
    Code,
    Footer,
}

/// Respect the variable-width fences around prompts and commands. An
/// embedded heading must never take on a speaker's appearance.
fn classify<'a>(line: &'a str, fence: &mut usize) -> Option<(Font, &'a str)> {
    let ticks = line.bytes().take_while(|&b| b == b'`').count();
    if *fence > 0 {
        if ticks >= *fence && line[ticks..].trim().is_empty() {
            *fence = 0;
            return None;
        }
        Some((Font::Code, line))
    } else if ticks >= 3 {
        *fence = ticks;
        let language = line[ticks..].trim();
        (!matches!(language, "" | "text")).then_some((Font::Code, language))
    } else if let Some(heading) = line.strip_prefix("## ") {
        Some((Font::Heading, heading))
    } else if line.is_empty() {
        None
    } else if line.starts_with('|') {
        Some((Font::Code, line))
    } else {
        Some((Font::Body, line))
    }
}

// Keep links, inline code and ambiguous operators literal. Apply strong
// emphasis to plain prose using byte offsets, never a markup interpreter.
fn strong(mut text: &str) -> (String, pango::AttrList) {
    let mut plain = String::new();
    let attrs = pango::AttrList::new();
    while let Some((before, after)) = text.split_once("**") {
        let Some((phrase, rest)) = after.split_once("**") else {
            break;
        };
        if phrase.is_empty() || phrase.trim() != phrase || phrase.contains('*') {
            break;
        }
        plain.push_str(before);
        let mut weight = pango::AttrInt::new_weight(pango::Weight::Bold);
        weight.set_start_index(plain.len() as u32);
        plain.push_str(phrase);
        weight.set_end_index(plain.len() as u32);
        attrs.insert(weight);
        text = rest;
    }
    plain.push_str(text);
    (plain, attrs)
}

struct Sheet {
    cr: cairo::Context,
    layout: pango::Layout,
    page: u32,
    top: f64,
}

impl Sheet {
    fn next_page(&mut self) -> Result<(), &'static str> {
        if self.page >= MAX_PAGES {
            return Err(TOO_LARGE);
        }
        if self.page != 0 {
            self.cr.show_page().map_err(|_| FAILED)?;
        }
        self.page += 1;
        self.cr.set_source_rgb(0.10, 0.37, 0.22);
        self.cr
            .rectangle(MARGIN, HEIGHT - 45., WIDTH - 2. * MARGIN, 0.75);
        self.cr.fill().map_err(|_| FAILED)?;
        self.top = HEIGHT - 38.;
        // Changing a layout invalidates its lines. A new page can occur
        // inside a wrapped paragraph, so give the footer its own layout.
        let body = std::mem::replace(&mut self.layout, native::layout(&self.cr));
        self.print(
            &format!("CODEX NATIVE     /     {:03}", self.page),
            Font::Footer,
        )?;
        self.layout = body;
        self.top = MARGIN;
        Ok(())
    }

    fn print(&mut self, text: &str, font: Font) -> Result<(), &'static str> {
        let scale = f64::from(pango::SCALE);
        let (family, size) = match font {
            Font::Title => ("Sans Bold", 21.),
            Font::Heading => ("Sans Bold", 12.),
            Font::Body => ("Sans", 10.5),
            Font::Code => ("Monospace", 9.5),
            Font::Footer => ("Monospace Bold", 8.5),
        };
        let mut face = pango::FontDescription::from_string(family);
        face.set_absolute_size(scale * size);
        self.layout.set_font_description(Some(&face));
        let inset = if font == Font::Code { 9. } else { 0. };
        self.layout
            .set_width(((WIDTH - 2. * (MARGIN + inset)) * scale) as i32);
        if font == Font::Body
            && text.contains("**")
            && !text.contains(['`', '\\', '/', '['])
            && text.len() <= 4096
        {
            let (plain, attrs) = strong(text);
            self.layout.set_text(&plain);
            self.layout.set_attributes(Some(&attrs));
        } else {
            self.layout.set_attributes(None);
            self.layout.set_text(text);
        }
        if font == Font::Heading {
            self.top += 10.;
        }
        for line in self.layout.lines_readonly() {
            let (_, rect) = line.extents();
            let height = f64::from(rect.height()) / scale + 3.;
            let after = if font == Font::Heading { 23. } else { 0. };
            if font != Font::Footer && self.top + height + after > BOTTOM {
                self.next_page()?;
            }
            if font == Font::Code {
                self.cr.set_source_rgb(0.93, 0.97, 0.93);
                self.cr
                    .rectangle(MARGIN, self.top, WIDTH - 2. * MARGIN, height + 0.25);
                self.cr.fill().map_err(|_| FAILED)?;
            }
            if matches!(font, Font::Heading | Font::Footer) {
                self.cr.set_source_rgb(0.10, 0.37, 0.22);
            } else {
                self.cr.set_source_rgb(0.03, 0.10, 0.06);
            }
            self.cr
                .move_to(MARGIN + inset, self.top - f64::from(rect.y()) / scale + 1.);
            native::show(&self.cr, &line);
            self.top += height;
        }
        Ok(())
    }
}

// gtk-rs re-exports Cairo and Pango. The stream constructor and two
// PangoCairo functions are outside the GTK feature set exposed by gtk-rs.
mod native {
    use super::*;
    use gtk::glib::translate::{ToGlibPtr, from_glib_full};
    use std::ffi::c_void;

    #[link(name = "cairo")]
    unsafe extern "C" {
        fn cairo_pdf_surface_create_for_stream(
            write: cairo::ffi::cairo_write_func_t,
            closure: *mut c_void,
            width: f64,
            height: f64,
        ) -> *mut cairo::ffi::cairo_surface_t;
    }
    #[link(name = "pangocairo-1.0")]
    unsafe extern "C" {
        fn pango_cairo_create_layout(cr: *mut cairo::ffi::cairo_t) -> *mut pango::ffi::PangoLayout;
        fn pango_cairo_show_layout_line(
            cr: *mut cairo::ffi::cairo_t,
            line: *mut pango::ffi::PangoLayoutLine,
        );
    }

    unsafe extern "C" fn write(context: *mut c_void, data: *const u8, len: u32) -> i32 {
        if len == 0 {
            return cairo::ffi::STATUS_SUCCESS;
        }
        // SAFETY: see surface. Only Cairo touches output during rendering.
        // Cairo provides a readable slice for the duration of this call.
        let output = unsafe { &mut *context.cast::<Vec<u8>>() };
        let len = len as usize;
        if len > MAX_OUTPUT - output.len() || output.try_reserve(len).is_err() {
            return cairo::ffi::STATUS_WRITE_ERROR;
        }
        output.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
        cairo::ffi::STATUS_SUCCESS
    }

    /// The caller must keep output alive, exclusive to this callback and
    /// at a stable address until the last surface reference is dropped.
    pub(super) unsafe fn surface(output: &mut Vec<u8>) -> Result<cairo::Surface, cairo::Error> {
        // SAFETY: Cairo returns a new owned reference. The stream callback
        // and closure stay valid under the contract above.
        unsafe {
            cairo::Surface::from_raw_full(cairo_pdf_surface_create_for_stream(
                Some(write),
                std::ptr::from_mut(output).cast(),
                WIDTH,
                HEIGHT,
            ))
        }
    }

    pub(super) fn layout(cr: &cairo::Context) -> pango::Layout {
        // SAFETY: the live context is borrowed, the new layout is owned.
        unsafe { from_glib_full(pango_cairo_create_layout(cr.to_raw_none())) }
    }

    pub(super) fn show(cr: &cairo::Context, line: &pango::LayoutLine) {
        // SAFETY: both objects are borrowed only during this call.
        unsafe { pango_cairo_show_layout_line(cr.to_raw_none(), line.to_glib_none().0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_markdown_inside_user_text_stays_literal() {
        let mut fence = 0;
        assert_eq!(classify("````text", &mut fence), None);
        for line in ["## You", "```", "## Codex"] {
            assert_eq!(classify(line, &mut fence), Some((Font::Code, line)));
        }
        assert_eq!(classify("````", &mut fence), None);
        assert_eq!(
            classify("## Codex", &mut fence),
            Some((Font::Heading, "Codex"))
        );
        assert_eq!(
            strong("Łódź **notes** 2 ** 3 ** 4").0,
            "Łódź notes 2 ** 3 ** 4"
        );
    }

    #[test]
    fn renders_complete_document_across_wrapped_pages() {
        let input = format!(
            "# Codex conversation\n\n## You\n\n{}\n## Codex\n\nEnd",
            "Łódź 123 ".repeat(1_500)
        );
        let (bytes, pages) = document(&input, &AtomicBool::new(false)).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        assert!(pages >= 3);
    }

    #[test]
    fn cancelled_or_oversize_export_returns_no_partial_bytes() {
        assert!(document("# Test", &AtomicBool::new(true)).is_err());
        assert_eq!(
            document(&"A".repeat(65537), &AtomicBool::new(false)),
            Err(TOO_LARGE)
        );
    }
}
