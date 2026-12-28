//! On-demand GIF playback. Keep only a poster until the user presses Play.
//! GIF block lengths let us budget complete canvas frames before decoding.
use super::{Event, MAX_BYTES, Pixels, artifacts, hint, texture};
use gtk::{gdk, gdk_pixbuf::prelude::*, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    hash::{DefaultHasher, Hasher},
    io::Read,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

const MAX_FRAMES: usize = 512;
const MAX_PIXELS: usize = 32_000_000;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Info {
    pub first_end: usize,
    size: (usize, usize),
    frames: usize,
    fingerprint: u64,
}

fn word(bytes: &[u8]) -> usize {
    u16::from_le_bytes([bytes[0], bytes[1]]) as usize
}

fn table_size(flags: u8) -> usize {
    if flags & 128 != 0 {
        6 << (flags & 7)
    } else {
        0
    }
}

impl Info {
    fn fits(self) -> bool {
        self.frames <= MAX_FRAMES && self.size.0 * self.size.1 <= MAX_PIXELS / self.frames
    }
}

pub(super) fn inspect(data: &[u8]) -> Option<Info> {
    if data.len() > MAX_BYTES || data.len() < 13 || super::image_format(data)? != "gif" {
        return None;
    }
    let size = (word(&data[6..]), word(&data[8..]));
    if size.0 == 0
        || size.1 == 0
        || size.0 > 16384
        || size.1 > 16384
        || size.0 * size.1 > MAX_PIXELS
    {
        return None;
    }
    let mut pos = 13 + table_size(data[10]);
    let (mut frames, mut first_end) = (0, 0);
    loop {
        let marker = *data.get(pos)?;
        pos += 1;
        match marker {
            0x3b => break,
            0x21 => pos += 1, // Extension label, then sub-blocks
            0x2c => {
                let d = data.get(pos..pos + 9)?;
                let (w, h) = (word(&d[4..]), word(&d[6..]));
                if w == 0 || h == 0 || word(d) + w > size.0 || word(&d[2..]) + h > size.1 {
                    return None;
                }
                pos += 9 + table_size(d[8]) + 1; // local palette and LZW code size
            }
            _ => return None,
        }
        loop {
            let count = usize::from(*data.get(pos)?);
            pos += 1 + count;
            if count == 0 {
                break;
            }
        }
        if marker == 0x2c {
            frames += 1;
            if frames == 1 {
                first_end = pos;
            }
        }
    }
    let mut hasher = DefaultHasher::new();
    hasher.write(data);
    (frames > 0).then_some(Info {
        first_end,
        size,
        frames,
        fingerprint: hasher.finish(),
    })
}

type Frame<T> = (Duration, T);

fn decode(bytes: &[u8], info: Info) -> Option<Vec<Frame<Pixels>>> {
    if inspect(bytes)? != info || !info.fits() {
        return None;
    }
    let loader = gtk::gdk_pixbuf::PixbufLoader::with_type("gif").ok()?;
    let result = loader.write(bytes);
    loader.close().ok()?;
    result.ok()?;
    let gif = loader.animation()?;
    if gif.is_static_image() {
        return None;
    }
    let mut time = SystemTime::UNIX_EPOCH;
    let iter = gif.iter(Some(time));
    let mut frames = Vec::with_capacity(info.frames);
    for n in 0..info.frames {
        if n > 0 && !iter.advance(time) {
            return None;
        }
        let frame = iter.pixbuf();
        let (width, height) = (frame.width(), frame.height());
        if (width as usize, height as usize) != info.size {
            return None;
        }
        // Some decoders composite in place. Snapshot before advancing.
        let stride = frame.rowstride() as usize;
        let pixels = frame.read_pixel_bytes();
        if stride > 4 * info.size.0 || pixels.len() > stride * info.size.1 {
            return None;
        }
        let delay = iter.delay_time().unwrap_or(Duration::from_millis(100));
        frames.push((
            delay.max(Duration::from_millis(20)),
            Pixels {
                width,
                height,
                stride,
                alpha: frame.has_alpha(),
                bytes: glib::Bytes::from(&*pixels),
            },
        ));
        time += delay;
    }
    Some(frames)
}

enum Source {
    Stored(std::sync::Weak<[u8]>),
    File(PathBuf),
}

impl Source {
    fn load(self, info: Info, ticket: std::sync::Weak<()>) -> Option<Vec<Frame<Pixels>>> {
        // Rapid changes of focus or repeated clicks must not decode several
        // full clips concurrently, even while a previous job is unwinding.
        static LOCK: Mutex<()> = Mutex::new(());
        let _lock = LOCK.lock().ok()?;
        if ticket.strong_count() == 0 {
            return None;
        }
        match self {
            Self::Stored(bytes) => decode(&bytes.upgrade()?, info),
            Self::File(path) => {
                let mut bytes = Vec::new();
                let file = crate::explorer::Selection::for_path(&path)
                    .ok()?
                    .open()
                    .ok()?
                    .1;
                file.take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                decode(&bytes, info)
            }
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Weak<Player>> = RefCell::default();
}

struct Player {
    picture: gtk::Picture,
    poster: gdk::Texture,
    play: gtk::Button,
    stop: gtk::Button,
    repeat: gtk::CheckButton,
    caption: gtk::Label,
    info: Info,
    frames: RefCell<Vec<Frame<gdk::Texture>>>,
    loading: RefCell<Option<Arc<()>>>,
    index: Cell<usize>,
    running: Cell<bool>,
    generation: Cell<u64>,
}

impl Player {
    fn invalidate(&self) -> u64 {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        generation
    }
    fn reset(&self) {
        self.invalidate();
        self.loading.take();
        self.running.set(false);
        self.index.set(0);
        self.picture.set_paintable(Some(&self.poster));
        self.frames.borrow_mut().clear();
        self.play.set_sensitive(true);
        self.play.set_label("Play GIF");
        self.stop.set_sensitive(false);
        self.caption
            .set_text(&format!("{} frames", self.info.frames));
    }

    fn show(self: &Rc<Self>, generation: u64) {
        let index = self.index.get();
        let frames = self.frames.borrow();
        let (delay, frame) = &frames[index];
        self.picture.set_paintable(Some(frame));
        self.caption
            .set_text(&format!("{} / {}", index + 1, frames.len()));
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(*delay, move || {
            let Some(s) = weak.upgrade().filter(|s| s.generation.get() == generation) else {
                return;
            };
            let next = (index + 1) % s.info.frames;
            if next == 0 && !s.repeat.is_active() {
                s.reset();
            } else {
                s.index.set(next);
                s.show(generation);
            }
        });
    }

    fn toggle(self: &Rc<Self>, source: Option<Source>) {
        let generation = self.invalidate();
        if self.running.get() {
            self.running.set(false);
            self.play.set_label("Resume");
            return;
        }
        if let Some(other) = ACTIVE.replace(Rc::downgrade(self)).upgrade()
            && !Rc::ptr_eq(self, &other)
        {
            other.reset();
        }
        self.running.set(true);
        self.stop.set_sensitive(true);
        if !self.frames.borrow().is_empty() {
            self.play.set_label("Pause");
            self.show(generation);
            return;
        }
        self.play.set_sensitive(false);
        self.caption.set_text("Loading…");
        let weak = Rc::downgrade(self);
        let info = self.info;
        let token = Arc::new(());
        let ticket = Arc::downgrade(&token);
        self.loading.replace(Some(token));
        glib::MainContext::default().spawn_local(async move {
            let decoded = gio::spawn_blocking(move || source?.load(info, ticket))
                .await
                .ok()
                .flatten();
            let Some(s) = weak.upgrade().filter(|s| s.generation.get() == generation) else {
                return;
            };
            s.loading.take();
            let Some(frames) = decoded else {
                s.reset();
                s.caption.set_text("GIF unavailable · reopen chat");
                return;
            };
            *s.frames.borrow_mut() = frames.into_iter().map(|(d, p)| (d, texture(p))).collect();
            s.play.set_sensitive(true);
            s.play.set_label("Pause");
            s.show(generation);
        });
    }
}

pub(super) fn mount(
    holder: &gtk::Box,
    picture: &gtk::Picture,
    poster: gdk::Texture,
    info: Info,
    slot: artifacts::Slot,
    target: Option<PathBuf>,
) {
    if info.frames < 2 {
        return;
    }
    if !info.fits() {
        holder.append(&hint("GIF · too large for playback · first frame only"));
        return;
    }
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.add_css_class("code-toolbar");
    let player = Rc::new(Player {
        picture: picture.clone(),
        poster,
        info,
        play: gtk::Button::new(),
        stop: gtk::Button::with_label("Stop"),
        repeat: gtk::CheckButton::with_label("Loop"),
        caption: hint(""),
        index: Cell::new(0),
        running: Cell::new(false),
        generation: Cell::new(0),
        frames: RefCell::default(),
        loading: RefCell::default(),
    });
    player.reset();
    player.play.set_width_request(84);
    player.repeat.set_active(true);
    for b in [&player.play, &player.stop] {
        b.add_css_class("code-action");
        bar.append(b);
    }
    bar.append(&player.repeat);
    player.caption.set_ellipsize(gtk::pango::EllipsizeMode::End);
    player.caption.set_hexpand(true);
    player.caption.set_xalign(1.);
    bar.append(&player.caption);
    let weak = Rc::downgrade(&player);
    player.play.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            let source = match slot.embedded() {
                Some(Event::PreviewImage(_, data)) => Some(Source::Stored(Arc::downgrade(&data))),
                _ => target.clone().map(Source::File),
            };
            s.toggle(source);
        }
    });
    let weak = Rc::downgrade(&player);
    player.stop.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            s.reset();
        }
    });
    holder.connect_unmap(move |_| player.reset());
    holder.append(&bar);
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff";
    const FRAME: &[u8] = b",\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0";
    fn gif(frames: usize) -> Vec<u8> {
        let mut bytes = HEADER.to_vec();
        // Punctuation in comments and extension data is not a frame boundary.
        bytes.extend_from_slice(b"!\xfe\x05,;;,,\0");
        for _ in 0..frames {
            bytes.extend_from_slice(FRAME);
        }
        bytes.push(b';');
        bytes
    }
    #[test]
    fn locates_first_frame_without_mutating_the_original() {
        let bytes = gif(2);
        let info = inspect(&bytes).unwrap();
        assert_eq!(info.frames, 2);
        assert!(info.fits());
        let poster = [&bytes[..info.first_end], b";"].concat();
        assert_eq!(poster, gif(1));
        assert_eq!(inspect(&poster).unwrap().frames, 1);
        assert_eq!(bytes, gif(2));
    }
    #[test]
    fn rejects_truncation_and_invalid_canvas_geometry() {
        let mut bytes = gif(2);
        for n in 0..bytes.len() {
            assert!(inspect(&bytes[..n]).is_none());
        }
        bytes[6] = 0;
        assert!(inspect(&bytes).is_none());
        bytes[6] = 1;
        let x = bytes.len() - FRAME.len();
        bytes[x] = 1;
        assert!(inspect(&bytes).is_none());
    }
    #[test]
    fn total_budget_uses_composited_area_not_dirty_rectangles() {
        assert!(!inspect(&gif(MAX_FRAMES + 1)).unwrap().fits());
        let mut bytes = gif(3);
        bytes[6..10].copy_from_slice(b"\0\x10\0\x10");
        assert!(!inspect(&bytes).unwrap().fits());
    }
    #[test]
    fn changed_input_and_cancelled_load_are_rejected_before_decode() {
        let mut bytes = gif(2);
        let info = inspect(&bytes).unwrap();
        bytes[13] = 255;
        assert!(decode(&bytes, info).is_none());
        let data: Arc<[u8]> = gif(2).into();
        assert!(
            Source::Stored(Arc::downgrade(&data))
                .load(info, std::sync::Weak::new())
                .is_none()
        );
    }
}
