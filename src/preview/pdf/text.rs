//! A PDF's text layer is requested only when searching. Use the same open
//! descriptor as the rendered page, even for workspace-relative selections.
use super::{Pane, Viewer};
use crate::find::Span;
use gtk::{cairo, gio, glib, prelude::*};
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt,
    rc::Rc,
    sync::{Arc, Mutex},
};

pub(in crate::preview) const EDGE: i32 = 1440;
const CHANGED: &str = "PDF changed. Reopen the file.";
const UNAVAILABLE: &str = "PDF text unavailable. Check pdftotext and the document.";
const LARGE: &str = "PDF text exceeds the search limit.";
const EMPTY: &str = "No searchable text in this PDF.";
const MAX_TEXT: usize = 1_048_576;
const MAX_TSV: usize = 12 * 1_048_576;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::preview) struct Version(u64, u64, u64, i64, i64);
impl From<&Metadata> for Version {
    fn from(m: &Metadata) -> Self {
        Self(m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec())
    }
}
pub(in crate::preview) struct Source {
    file: File,
    version: Version,
}
impl Source {
    pub(in crate::preview) fn new(file: File, version: Version) -> Result<Self, &'static str> {
        let s = Self { file, version };
        s.check()?;
        Ok(s)
    }
    fn check(&self) -> Result<(), &'static str> {
        if self.version == Version::from(&self.file.metadata().map_err(|_| CHANGED)?) {
            Ok(())
        } else {
            Err(CHANGED)
        }
    }
    pub(super) fn render(&mut self, page: u32, edge: i32) -> Option<Vec<u8>> {
        self.check().ok()?;
        let n = page.to_string();
        let bytes = crate::preview::run(
            &mut self.file,
            "/usr/bin/pdftocairo",
            &[
                "-png",
                "-singlefile",
                "-scale-to",
                &edge.to_string(),
                "-f",
                &n,
                "-l",
                &n,
                "-",
                "-",
            ],
            12 * crate::preview::MB,
        )
        .ok()?;
        self.check().ok()?;
        Some(bytes)
    }

    fn extract(&mut self, total: u32) -> Result<Arc<Index>, &'static str> {
        self.check()?;
        let data = crate::preview::run(
            &mut self.file,
            "/usr/bin/pdftotext",
            &["-tsv", "-enc", "UTF-8", "-", "-"],
            MAX_TSV,
        )
        .map_err(|e| {
            if e.contains("too large") {
                LARGE
            } else {
                UNAVAILABLE
            }
        })?;
        self.check()?;
        Index::parse(std::str::from_utf8(&data).map_err(|_| UNAVAILABLE)?, total).map(Arc::new)
    }
}

#[derive(Clone, Copy, Debug)]
struct Word {
    offset: i32,
    page: u32,
    rect: [f64; 4],
}
pub(in crate::preview) struct Index {
    pub text: glib::GString,
    words: Vec<Word>,
}

fn coord(raw: &str) -> Result<f64, &'static str> {
    raw.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or(UNAVAILABLE)
}
impl Index {
    fn parse(data: &str, total: u32) -> Result<Self, &'static str> {
        let mut words = Vec::new();
        let mut text = String::new();
        let mut offset = 0;
        let mut page = 0;
        let mut factor = 0.;
        let mut gap = "";
        for line in data.lines() {
            if !(line.starts_with("1\t") || line.starts_with("5\t")) {
                continue;
            }
            let col: Vec<_> = line.splitn(12, '\t').collect();
            if col.len() != 12 {
                return Err(UNAVAILABLE);
            }
            let n = col[1].parse::<u32>().map_err(|_| UNAVAILABLE)?;
            let w = coord(col[8])?;
            let h = coord(col[9])?;
            if col[0] == "1" {
                if n != page + 1 || n > total || w <= 0. || h <= 0. {
                    return Err(UNAVAILABLE);
                }
                page = n;
                // The coordinates already include /Rotate. Some Poppler
                // versions report unrotated dimensions in the page record.
                factor = f64::from(EDGE) / w.max(h);
                if !words.is_empty() {
                    gap = "\x0c";
                }
                continue;
            }
            if n != page || page == 0 {
                return Err(UNAVAILABLE);
            }
            let value = col[11].trim();
            if value.is_empty() || value.chars().any(char::is_control) || w <= 0. || h <= 0. {
                continue;
            }
            let rect = [coord(col[6])?, coord(col[7])?, w, h].map(|c| c * factor);
            if !rect
                .iter()
                .all(|v| v.is_finite() && v.abs() <= f64::from(EDGE) * 2.)
            {
                continue;
            }
            if text.len() + gap.len() + value.len() > MAX_TEXT || words.len() >= 160_000 {
                return Err(LARGE);
            }
            text.push_str(gap);
            offset += gap.len() as i32;
            words.push(Word { offset, page, rect });
            text.push_str(value);
            offset += value.chars().count() as i32;
            gap = " ";
        }
        if page != total {
            return Err(UNAVAILABLE);
        }
        if words.is_empty() {
            return Err(EMPTY);
        }
        Ok(Self {
            text: text.into(),
            words,
        })
    }
    fn words(&self, span: Span) -> &[Word] {
        let first = self
            .words
            .partition_point(|w| w.offset <= span.start)
            .saturating_sub(1);
        let last = self.words.partition_point(|w| w.offset < span.end);
        &self.words[first..last]
    }
}

pub(super) struct Document {
    version: Version,
    // Both converters rewind this same descriptor. Serialize them only on
    // worker threads so search and zoom cannot advance each other's offsets.
    pub(super) source: Arc<Mutex<Source>>,
    extracting: bool,
    index: Option<Result<Arc<Index>, &'static str>>,
    mark: Vec<Word>,
    queued: bool,
}
pub(super) fn accept(v: &Viewer, source: Source) -> Result<(), &'static str> {
    let mut slot = v.document.borrow_mut();
    match slot.as_ref() {
        Some(doc) if doc.version != source.version => return Err(CHANGED),
        Some(_) => (),
        None => {
            *slot = Some(Document {
                version: source.version,
                source: Arc::new(Mutex::new(source)),
                extracting: false,
                index: None,
                mark: vec![],
                queued: false,
            })
        }
    }
    Ok(())
}

pub(in crate::preview) fn index(s: &Pane) -> Option<Result<Arc<Index>, &'static str>> {
    let v = &s.pdf;
    let mut slot = v.document.borrow_mut();
    let doc = slot.as_mut()?;
    if let Some(result) = &doc.index {
        return Some(result.clone());
    }
    if doc.extracting {
        return None;
    }
    doc.extracting = true;
    let source = doc.source.clone();
    let total = v.total.get();
    let ticket = v.serial.get();
    let weak = Rc::downgrade(s);
    glib::MainContext::default().spawn_local(async move {
        let result =
            gio::spawn_blocking(move || source.lock().map_err(|_| UNAVAILABLE)?.extract(total))
                .await
                .unwrap_or(Err(UNAVAILABLE));
        if let Some(s) = weak.upgrade().filter(|s| s.pdf.serial.get() == ticket) {
            if let Some(doc) = s.pdf.document.borrow_mut().as_mut() {
                doc.index = Some(result);
                doc.extracting = false;
            }
            crate::preview::search::pdf_ready(&s);
        }
    });
    None
}

pub(in crate::preview) fn reset_hit(s: &Pane) {
    if let Some(doc) = s.pdf.document.borrow_mut().as_mut() {
        doc.mark.clear();
        doc.queued = false;
        s.pdf.area.queue_draw();
    }
}

pub(in crate::preview) fn highlight(s: &Pane, hit: Span) {
    let v = &s.pdf;
    let mut slot = v.document.borrow_mut();
    let Some(doc) = slot.as_mut() else { return };
    let Some(Ok(index)) = &doc.index else { return };
    doc.mark = index.words(hit).to_vec();
    doc.queued = true;
    drop(slot);
    rendered(s);
}

// While another page renders, remember only the most recent request.
pub(in crate::preview) fn rendered(s: &Pane) {
    let v = &s.pdf;
    if !v.pages.is_sensitive() {
        return;
    }
    let mut slot = v.document.borrow_mut();
    let Some(doc) = slot.as_mut().filter(|doc| doc.queued) else {
        return;
    };
    doc.queued = false;
    let Some(page) = doc.mark.first().map(|w| w.page) else {
        return;
    };
    drop(slot);
    if page == v.page.get() {
        center(s);
        v.area.queue_draw();
    } else {
        s.render(Some(page), 0);
    }
}

pub(super) fn draw(v: &Viewer, cr: &cairo::Context) {
    let slot = v.document.borrow();
    let Some(doc) = slot.as_ref() else { return };
    cr.set_line_width((1.2 / v.scale.get()).max(1.));
    for word in doc.mark.iter().filter(|w| w.page == v.page.get()) {
        let [x, y, w, h] = word.rect;
        cr.rectangle(x - 2., y - 2., w + 4., h + 4.);
        cr.set_source_rgba(1., 0.72, 0.12, 0.38);
        let _ = cr.fill_preserve();
        cr.set_source_rgb(0.94, 0.46, 0.08);
        let _ = cr.stroke();
    }
}

pub(super) fn center(s: &Pane) {
    let v = &s.pdf;
    let slot = v.document.borrow();
    let Some(hit) = slot
        .as_ref()
        .and_then(|d| d.mark.first())
        .filter(|w| w.page == v.page.get())
    else {
        return;
    };
    let raster = v.raster.borrow();
    let Some(image) = raster.as_ref() else { return };
    let [x, y, w, h] = hit.rect;
    let (x, y) = (x + w / 2., y + h / 2.);
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let (x, y) = match v.rotation.get() {
        1 => (h - y, x),
        2 => (w - x, h - y),
        3 => (y, w - x),
        _ => (x, y),
    };
    for (adj, p) in [(s.scroll.hadjustment(), x), (s.scroll.vadjustment(), y)] {
        adj.set_value(p * v.scale.get() - adj.page_size() / 2.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = "1\t1\t0\t0\t0\t0\t0\t0\t400\t800\t-1\t###PAGE###\n";
    const WORD: &str = "5\t1\t0\t0\t0\t0\t40\t60\t100\t12\t100\t";
    #[test]
    fn phrase_offsets_survive_unicode_and_end_at_page_boundaries() {
        let one = format!("{PAGE}{WORD}Łódź\n{WORD}notes\n");
        let two = format!(
            "{}{}agenda\n",
            PAGE.replacen("\t1", "\t2", 1),
            WORD.replacen("\t1", "\t2", 1)
        );
        let index = Index::parse(&(one + &two), 2).unwrap();
        assert_eq!(index.text.as_str(), "Łódź notes\x0cagenda");
        let hits = crate::find::text_matches(index.text.as_gstr(), "ŁÓDŹ n");
        assert_eq!(index.words(hits[0]).len(), 2);
        let hit = crate::find::text_matches(index.text.as_gstr(), "agenda")[0];
        let words = index.words(hit);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].page, 2);
        assert_eq!(words[0].rect, [72., 108., 180., 21.6]);
        assert!(crate::find::text_matches(index.text.as_gstr(), "notes agenda").is_empty());
    }
    #[test]
    fn missing_text_and_inconsistent_geometry_do_not_generate_marks() {
        assert_eq!(Index::parse(PAGE, 1).err(), Some(EMPTY));
        assert_eq!(Index::parse(PAGE, 2).err(), Some(UNAVAILABLE));
        assert!(Index::parse(&format!("{PAGE}{}notes", WORD.replace("100", "NaN")), 1).is_err());
        assert!(
            Index::parse(&format!("{PAGE}{}notes", WORD.replacen("\t1", "\t2", 1)), 1).is_err()
        );
        let giant = "a".repeat(MAX_TEXT + 1);
        assert_eq!(
            Index::parse(&format!("{PAGE}{WORD}{giant}"), 1).err(),
            Some(LARGE)
        );
    }
    #[test]
    fn pdf_descriptor_detects_an_in_place_change() {
        let path = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let mut file = File::create_new(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let version = Version::from(&file.metadata().unwrap());
        std::io::Write::write_all(&mut file, b"changed").unwrap();
        assert_eq!(Source::new(file, version).err(), Some(CHANGED));
    }
}
