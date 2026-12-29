//! Transcript attachments. A missing working directory is a hard boundary:
//! imported or web conversations can never cause a local file lookup.
use super::{inline, items, selectable, string};
use crate::{Event, Sender, emit, preview::image_format};
use gtk::{gdk, gio, glib, prelude::*};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "transcript/animation.rs"]
mod animation;
#[path = "transcript/artifacts.rs"]
mod artifacts;

const MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_ENCODED: usize = 4 * MAX_BYTES.div_ceil(3) + 96;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Image,
    Audio,
    Video,
    File,
}

fn kind(path: &Path) -> Kind {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Kind::Image,
        "mp3" | "flac" | "m4a" | "aac" | "wav" | "oga" | "ogg" | "opus" => Kind::Audio,
        "mp4" | "webm" | "mkv" | "mov" | "m4v" | "ogv" | "avi" => Kind::Video,
        _ => Kind::File,
    }
}

pub(super) fn local(cwd: &Path, raw: &str) -> Option<PathBuf> {
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    let raw = raw.trim().trim_matches(['<', '>']);
    let raw = match raw
        .strip_prefix("file://")
        .or_else(|| raw.strip_prefix("sandbox:"))
    {
        Some(path) if path.starts_with('/') => path,
        Some(_) => return None,
        None => raw,
    };
    if raw.starts_with("//") || raw.starts_with('#') || raw.is_empty() || raw.contains("://") {
        return None;
    }
    let mut name = raw.split(['#', '?']).next()?;
    for _ in 0..2 {
        if let Some((before, num)) = name.rsplit_once(':')
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
        {
            name = before;
        }
    }
    if name.contains(':') || name.is_empty() {
        return None;
    }
    let bytes = name.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = name
                .get(i + 1..i + 3)
                .and_then(|s| u8::from_str_radix(s, 16).ok())
        {
            decoded.push(byte);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    if decoded.chars().any(char::is_control) || decoded.starts_with("//") || decoded.contains(':') {
        return None;
    }
    let path = Path::new(&decoded);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    Some(cwd.join(path))
}

// Codex file links can use source.rs:10:2 or source.rs#L10-L14.
// The column is optional. Preview scrolls to the first line.
pub(super) fn source_line(s: &str) -> Option<u32> {
    let digits = if let Some((_, fragment)) = s.rsplit_once('#') {
        let line = fragment.strip_prefix('L')?;
        line.split_once('-').map_or(line, |(start, _)| start)
    } else {
        let (prefix, last) = s.split(['?', '#']).next()?.rsplit_once(':')?;
        if !last.bytes().all(|b| b.is_ascii_digit()) || last.is_empty() {
            return None;
        }
        prefix
            .rsplit_once(':')
            .map(|(_, n)| n)
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(last)
    };
    digits.parse().ok().filter(|n| *n > 0)
}
pub(super) fn link(s: &str) -> Option<(&str, &str, &str)> {
    let s = s.strip_prefix('[')?;
    let end = s.find(['[', ']'])?;
    let label = &s[..end];
    let tail = s[end..].strip_prefix("](")?;
    let mut depth = 0;
    for (pos, c) in tail.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => {
                let href = &tail[..pos];
                let href = href.split_once(" \"").map_or(href, |(url, _)| url);
                return Some((label, href.trim_matches(['<', '>']), &tail[pos + 1..]));
            }
            ')' => depth -= 1,
            _ => (),
        }
    }
    None
}

// Image markup is treated as a filename hint, never sent to an HTML engine.
fn source(tag: &str) -> Option<&str> {
    let lower = tag.to_ascii_lowercase();
    let index = lower.find("src")?;
    if !lower[..index].ends_with(char::is_whitespace) {
        return None;
    }
    let tail = tag[index + 3..]
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    match tail.chars().next()? {
        q @ ('"' | '\'') => tail[1..].split_once(q).map(|p| p.0),
        _ => tail.split_whitespace().next(),
    }
}

fn links(cwd: &Path, line: &str) -> (String, Vec<(String, PathBuf)>) {
    let mut text = String::new();
    let mut paths = Vec::new();

    let mut rest = line;
    while let Some(i) = rest.find(['[', '<', '`']) {
        text.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with('`') {
            let width = inline::ticks(rest);
            let end = inline::code_end(rest, width).unwrap_or(width);
            text.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        if let Some((label, address, tail)) = link(rest) {
            let image = text.ends_with('!');
            if image {
                text.pop();
            }
            if let Some(path) = local(cwd, address) {
                if !image
                    && !label.is_empty()
                    && source_line(address).is_some()
                    && matches!(kind(&path), Kind::File)
                {
                    text.push_str(&rest[..rest.len() - tail.len()]);
                    rest = tail;
                    continue;
                }
                if !image && (!text.trim().is_empty() || !tail.trim().is_empty()) {
                    text.push_str(label);
                }
                paths.push((label.to_owned(), path));
            } else if address.starts_with("data:") {
                text.push_str(if label.is_empty() {
                    "[inline image]"
                } else {
                    label
                });
            } else {
                // Keep remote links intact for the native inline renderer.
                text.push_str(&rest[..rest.len() - tail.len()]);
            }
            rest = tail;
        } else if rest.starts_with('<')
            && let Some((tag, after)) = rest.split_once('>')
            && matches!(
                tag.split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "<img" | "<video" | "<audio" | "<source"
            )
            && let Some(src) = source(tag)
        {
            if let Some(path) = local(cwd, src) {
                paths.push((String::new(), path));
            } else {
                text.push_str("[external media]");
            }
            rest = after;
        } else {
            text.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    text.push_str(rest);
    // A Markdown example in a code span or a caption can look like a local
    // path. Review findings provide their own inline source links.
    let review = line.rsplit_once(" — /").is_some_and(|(_, p)| {
        p.rsplit_once(':')
            .is_some_and(|(_, suffix)| suffix.starts_with(|c: char| c.is_ascii_digit()))
    });
    if paths.is_empty() && !review && !line.contains("](") {
        for token in text.split_whitespace() {
            let word = token
                .trim_matches(['`', '*', '(', ')', '"', '\'', ',', ';'])
                .trim_end_matches('.');
            if !word.contains('.') {
                continue;
            }
            if let Some(path) = local(cwd, word)
                && (kind(&path) != Kind::File
                    || word.starts_with('/') && path.extension().is_some()
                    || path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                        matches!(s, "pdf" | "odt" | "ods" | "docx" | "pptx" | "xlsx")
                    }))
            {
                paths.push((String::new(), path));
            }
        }
    }
    (text, paths)
}

struct Pixels {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
}

fn image_data(encoded: &str) -> Option<Vec<u8>> {
    if encoded.is_empty() || encoded.len() > MAX_ENCODED || encoded.contains('\0') {
        return None;
    }
    let body = if encoded.starts_with("data:image/") {
        encoded.split_once(";base64,")?.1
    } else if encoded.contains(':') {
        return None;
    } else {
        encoded
    };
    let bytes = glib::base64_decode(body);
    (bytes.len() <= MAX_BYTES).then_some(bytes)
}

fn decode(data: &[u8], small: bool) -> Option<(Pixels, Option<animation::Info>)> {
    let format = image_format(data)?;
    let gif = if format == "gif" {
        Some(animation::inspect(data)?)
    } else {
        None
    };
    let loader = gtk::gdk_pixbuf::PixbufLoader::with_type(format).ok()?;
    let rejected = Rc::new(Cell::new(false));
    let check = rejected.clone();
    loader.connect_size_prepared(move |loader, w, h| {
        if w < 1 || h < 1 || w > 16384 || h > 16384 || i64::from(w) * i64::from(h) > 32_000_000 {
            check.set(true);
            loader.set_size(1, 1);
            return;
        }
        let (max_w, max_h) = if small { (560., 280.) } else { (1440., 640.) };
        let scale = (max_w / f64::from(w)).min(max_h / f64::from(h)).min(1.0);
        loader.set_size(
            (f64::from(w) * scale).round().max(1.) as i32,
            (f64::from(h) * scale).round().max(1.) as i32,
        );
    });
    // Load only the first frame into the transcript, even if a decoder
    // normally expands the entire sequence to extract a thumbnail.
    let written = match gif {
        Some(info) => loader
            .write(&data[..info.first_end])
            .and_then(|_| loader.write(b";")),
        None => loader.write(data),
    };
    loader.close().ok()?;
    written.ok()?;
    if rejected.get() {
        return None;
    }
    let pixbuf = loader.pixbuf()?;
    Some((
        Pixels {
            bytes: pixbuf.read_pixel_bytes(),
            width: pixbuf.width(),
            height: pixbuf.height(),
            stride: pixbuf.rowstride() as usize,
            alpha: pixbuf.has_alpha(),
        },
        gif,
    ))
}

// Use the bounded first frame already decoded on the image worker. Only
// embedded Codex images get an inline phone poster. Local files stay on tap.
fn phone_poster(p: &Pixels) -> Option<String> {
    use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
    let frame = Pixbuf::from_bytes(
        &p.bytes,
        Colorspace::Rgb,
        p.alpha,
        8,
        p.width,
        p.height,
        p.stride as i32,
    );
    let scale = (512. / f64::from(p.width))
        .min(320. / f64::from(p.height))
        .min(1.0);
    let w = (f64::from(p.width) * scale).round().max(1.) as i32;
    let h = (f64::from(p.height) * scale).round().max(1.) as i32;
    let thumb = frame.scale_simple(w, h, InterpType::Bilinear)?;
    let bytes = thumb.save_to_bufferv("jpeg", &[("quality", "75")]).ok()?;
    (bytes.len() <= 64 * 1024).then(|| glib::base64_encode(&bytes).to_string())
}

fn texture(p: Pixels) -> gdk::Texture {
    let format = if p.alpha {
        gdk::MemoryFormat::R8g8b8a8
    } else {
        gdk::MemoryFormat::R8g8b8
    };
    gdk::MemoryTexture::new(p.width, p.height, format, &p.bytes, p.stride).upcast()
}

pub(crate) fn thumbnail(data: &[u8]) -> Option<gdk::Texture> {
    decode(data, true).map(|(p, _)| texture(p))
}

fn raster(
    holder: &gtk::Box,
    path: Option<PathBuf>,
    data: Option<String>,
    small: bool,
    slot: artifacts::Slot,
    tx: Option<Sender>,
) {
    let target = path.clone();
    let weak = holder.downgrade();
    glib::MainContext::default().spawn_local(async move {
        if weak.upgrade().is_none() {
            return;
        }
        let pixels = gio::spawn_blocking(move || {
            // A history page can contain many large photos. Decode them serially.
            static SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _slot = SLOT.lock().ok()?;
            if let Some(path) = path
                && path.is_file()
                && let Ok(file) = std::fs::File::open(&path)
            {
                let mut bytes = Vec::new();
                if file
                    .take(MAX_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .is_ok()
                    && bytes.len() <= MAX_BYTES
                    && let Some(pixels) = decode(&bytes, small)
                {
                    return Some((pixels, None, None));
                }
            }
            let bytes = image_data(&data?)?;
            let pixels = decode(&bytes, small)?;
            let poster = if small { None } else { phone_poster(&pixels.0) };
            Some((pixels, Some(bytes), poster))
        })
        .await
        .ok()
        .flatten();
        let Some(holder) = weak.upgrade() else {
            return;
        };
        let Some(((p, gif), original, poster)) = pixels else {
            holder.append(&hint("Inline image unavailable"));
            return;
        };
        if let Some(bytes) = original {
            slot.image(bytes);
            if let Some(poster) = poster {
                slot.poster(poster);
            }
        }
        let height = p.height;
        let poster = texture(p);
        let image = gtk::Picture::for_paintable(&poster);
        image.set_can_shrink(true);
        image.set_content_fit(gtk::ContentFit::Contain);
        image.set_halign(if small {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        let height = height.min(if small { 140 } else { 320 });
        let preview_slot = slot.clone();
        let preview_path = target.clone();
        if let Some(tx) = tx {
            let button = gtk::Button::new();
            button.set_halign(image.halign());
            button.set_child(Some(&image));
            button.add_css_class("preview-image");
            button.set_cursor_from_name(Some("zoom-in"));
            button.set_tooltip_text(Some("Open image in Preview"));
            button.connect_clicked(move |button| {
                if let Some(event) = preview_slot
                    .embedded()
                    .or_else(|| preview_path.clone().map(Event::Preview))
                {
                    emit(&tx, event);
                } else if let Some(parent) = button.root().and_downcast::<gtk::Window>() {
                    gtk::AlertDialog::builder()
                        .message("Original image no longer in memory")
                        .detail("Reopen this chat to reload recently attached images.")
                        .build()
                        .show(Some(&parent));
                }
            });
            bounded_widget(&holder, &button, height);
        } else {
            bounded_widget(&holder, &image, height);
        }
        if let Some(info) = gif {
            animation::mount(&holder, &image, poster, info, slot, target);
        }
    });
}

fn hint(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.);
    label.add_css_class("minor");
    label
}

// Limit natural sizes of pictures and the video sink, even for 4K media.
fn bounded_widget(holder: &gtk::Box, child: &impl IsA<gtk::Widget>, height: i32) {
    let frame = gtk::Overlay::new();
    frame.set_height_request(height);
    frame.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    frame.add_overlay(child);
    frame.set_clip_overlay(child, true);
    holder.append(&frame);
}

fn playback_window(parent: &gtk::Window, path: &Path) {
    let video = kind(path) == Kind::Video;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let window = gtk::Window::builder()
        .title(name.as_ref())
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(if video { 720 } else { 540 })
        .default_height(if video { 450 } else { 80 })
        .build();
    artifacts::escape(&window);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.set_child(Some(&content));
    player(&content, path.to_owned(), video, true);
    window.present();
}

fn player(holder: &gtk::Box, path: PathBuf, video: bool, expanded: bool) {
    let weak = holder.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let file = gio::spawn_blocking(move || {
            if !path.is_file() {
                return None;
            }
            // Reject playlists or documents disguised as audio/video.
            let mut head = [0; 16];
            let n = std::fs::File::open(&path).ok()?.read(&mut head).ok()?;
            let magic = &head[..n];
            let supported = [
                &b"RIFF"[..],
                b"ID3",
                b"fLaC",
                b"OggS",
                b"\x1aE\xdf\xa3",
                b"FORM",
            ]
            .iter()
            .any(|s| magic.starts_with(s))
                || (n > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0)
                || matches!(magic.get(4..8), Some(b"ftyp" | b"moov" | b"wide" | b"mdat"));
            supported.then_some(path)
        })
        .await
        .ok()
        .flatten();
        let Some(holder) = weak.upgrade() else {
            return;
        };
        let Some(path) = file else {
            holder.append(&hint("Media unavailable"));
            return;
        };
        let stream = gtk::MediaFile::for_filename(path);
        if video {
            let video = gtk::Video::for_media_stream(Some(&stream));
            video.set_autoplay(false);
            if expanded {
                video.set_vexpand(true);
                holder.append(&video);
            } else {
                bounded_widget(&holder, &video, 252);
            }
        } else {
            let controls = gtk::MediaControls::new(Some(&stream));
            holder.append(&controls);
        }
        let error = hint("Playback unavailable · check your GStreamer codecs");
        error.set_visible(stream.error().is_some());
        let weak = error.downgrade();
        stream.connect_error_notify(move |s| {
            if let Some(e) = weak.upgrade() {
                e.set_visible(s.error().is_some());
            }
        });
        holder.append(&error);
        holder.connect_unmap(move |_| stream.pause());
    });
}

type PendingImages = HashMap<u64, (glib::WeakRef<gtk::Box>, bool, artifacts::Slot)>;

#[derive(Clone, Default)]
pub(super) struct Context {
    pub bookmarks: crate::bookmarks::Index,
    pub cwd: Option<PathBuf>,
    pub tx: Option<Sender>,
    pub turn: String,
    pending: Rc<RefCell<PendingImages>>,
    files: artifacts::Files,
}

impl Context {
    pub fn phone_files(&self, seen: &Value) -> serde_json::Value {
        self.files.phone_files(self.cwd.as_deref(), seen)
    }
    pub fn phone_download(&self, id: &str) -> Option<(String, Vec<u8>)> {
        self.files.phone_download(self.cwd.as_deref(), id)
    }
    pub fn clear(&mut self) {
        self.files = Default::default();
        self.pending.borrow_mut().clear();
        self.turn.clear();
        self.cwd = None;
    }
    pub fn older(&self) -> Self {
        Self {
            files: self.files.older(),
            ..self.clone()
        }
    }
    pub fn files(&self, parent: &gtk::ApplicationWindow) {
        self.files
            .show(parent, self.tx.as_ref(), self.cwd.as_deref());
    }
    pub fn prose(&self, rows: &gtk::Box, text: &str) {
        let paragraph = |text: &str| {
            let text = text.trim_matches('\n');
            if !text.trim().is_empty() {
                let label = selectable("reply");
                if self.tx.is_some() {
                    super::quote::label(&label);
                }
                inline::paragraph(self, &label, text);
                rows.append(&label);
            }
        };
        let Some(cwd) = &self.cwd else {
            paragraph(text);
            return;
        };
        let mut body = String::new();
        let mut seen = HashSet::new();
        for line in text.lines() {
            let (words, links) = links(cwd, line);
            body.push_str(&words);
            body.push('\n');
            for (name, path) in links {
                if !seen.insert(path.clone()) {
                    continue;
                }
                paragraph(&body);
                body.clear();
                self.file(rows, path, &name, false, None);
            }
        }
        paragraph(&body);
    }
    fn file(
        &self,
        rows: &gtk::Box,
        path: PathBuf,
        name: &str,
        small: bool,
        fallback: Option<String>,
    ) {
        let Some(tx) = self.tx.clone() else {
            return;
        };
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let slot = self.files.slot(small);
        slot.path(&path, name);
        card.add_css_class("asset");
        if small {
            card.set_margin_start(52);
        }
        let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("File");
        let title = if name.is_empty() || name == filename {
            filename.to_owned()
        } else {
            format!("{name}  ·  {filename}")
        };
        let button = gtk::Button::new();
        button.add_css_class("asset-link");
        button.set_tooltip_text(Some(&path.to_string_lossy()));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let label = gtk::Label::new(Some(&title.replace('\0', "�")));
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_hexpand(true);
        label.set_xalign(0.);
        let icon = match kind(&path) {
            Kind::Image => "image-x-generic-symbolic",
            Kind::Audio => "audio-x-generic-symbolic",
            Kind::Video => "video-x-generic-symbolic",
            _ => "text-x-generic-symbolic",
        };
        line.append(&crate::icons::icon(icon));
        line.append(&label);
        line.append(&gtk::Label::new(Some("Preview  ›")));
        button.set_child(Some(&line));
        let target = path.clone();
        let source = slot.clone();
        button.connect_clicked(move |b| {
            if matches!(kind(&target), Kind::Audio | Kind::Video)
                && let Some(parent) = b.root().and_downcast::<gtk::Window>()
            {
                playback_window(&parent, &target);
            } else {
                emit(
                    &tx,
                    source
                        .embedded()
                        .unwrap_or_else(|| Event::Preview(target.clone())),
                );
            }
        });
        card.append(&button);
        match kind(&path) {
            Kind::Image => raster(&card, Some(path), fallback, small, slot, self.tx.clone()),
            Kind::Audio => player(&card, path, false, false),
            Kind::Video => player(&card, path, true, false),
            Kind::File => {}
        }
        rows.append(&card);
    }

    fn inline(&self, rows: &gtk::Box, encoded: &str, small: bool, slot: artifacts::Slot) {
        if encoded.len() > MAX_ENCODED {
            rows.append(&hint("Image exceeds the inline preview limit"));
            return;
        }
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 0);
        raster(
            &box_,
            None,
            Some(encoded.to_owned()),
            small,
            slot,
            self.tx.clone(),
        );
        rows.append(&box_);
    }
    fn saved(&self, rows: &gtk::Box, id: &str, index: u32, small: bool) {
        let Some(tx) = self
            .tx
            .as_ref()
            .filter(|_| !self.turn.is_empty() && !id.is_empty())
        else {
            rows.append(&hint("Image reference unavailable"));
            return;
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.append(&hint("Loading image…"));
        rows.append(&holder);
        self.pending
            .borrow_mut()
            .insert(token, (holder.downgrade(), small, self.files.slot(small)));
        emit(
            tx,
            Event::ReadImage(self.turn.clone(), id.into(), index, token),
        );
    }
    pub fn image(&self, token: u64, result: &Value) {
        let Some((weak, small, slot)) = self.pending.borrow_mut().remove(&token) else {
            return;
        };
        if let Some(holder) = weak.upgrade() {
            if let Some(label) = holder.first_child() {
                holder.remove(&label);
            }
            if let Some(data) = result["url"]
                .as_str()
                .or_else(|| result["result"].as_str())
                .filter(|s| !s.is_empty())
            {
                self.inline(&holder, data, small, slot);
            } else {
                holder.append(&hint("Stored image unavailable"));
            }
        }
    }
    pub fn attached(&self, rows: &gtk::Box, paths: Vec<String>, pasted: Vec<String>) {
        if self.cwd.is_none() {
            return;
        }
        for p in paths {
            if Path::new(&p).is_absolute() && !p.contains('\0') {
                self.file(rows, p.into(), "", true, None);
            }
        }
        for uri in pasted {
            self.inline(rows, &uri, true, self.files.slot(true));
        }
    }
    pub fn history(&self, rows: &gtk::Box, item: &Value) {
        let Some(cwd) = &self.cwd else {
            return;
        };
        let mut index = 0;
        for piece in items(&item["content"]) {
            match string(&piece["type"]) {
                "localImage" | "localAudio" => {
                    let raw = string(&piece["path"]);
                    if !raw.is_empty() && !raw.contains('\0') {
                        self.file(rows, cwd.join(raw), "", true, None);
                    }
                    if piece["type"] == "localImage" {
                        index += 1;
                    }
                }
                "image" => {
                    let url = string(&piece["url"]);
                    if url.starts_with("data:image/") {
                        self.inline(rows, url, true, self.files.slot(true));
                    } else if piece["fileId"].is_string() || url.is_empty() {
                        self.saved(rows, string(&item["id"]), index, true);
                    }
                    index += 1;
                }
                "text" => {
                    let mut text = string(&piece["text"]);
                    while let Some((before, data)) = text
                        .strip_suffix("\n</codex-file>")
                        .and_then(|s| s.rsplit_once("\n\n<codex-file>\n"))
                    {
                        if let Ok(doc) = serde_json::from_str::<Value>(data)
                            && let Some(p) = doc["localPath"]
                                .as_str()
                                .filter(|p| Path::new(p).is_absolute() && !p.contains('\0'))
                        {
                            self.file(rows, p.into(), "", true, None);
                        }
                        text = before;
                    }
                }
                _ => {}
            }
        }
    }
    pub fn generated(&self, rows: &gtk::Box, item: &Value) {
        let Some(cwd) = &self.cwd else {
            return;
        };
        let data = string(&item["result"]);
        if let Some(path) = item["savedPath"]
            .as_str()
            .or_else(|| item["path"].as_str())
            .filter(|s| !s.is_empty() && !s.contains('\0'))
        {
            let fallback = (!data.is_empty() && data.len() <= MAX_ENCODED).then(|| data.to_owned());
            self.file(rows, cwd.join(path), "", false, fallback);
        } else if !data.is_empty() {
            self.inline(rows, data, false, self.files.slot(false));
        } else if item["status"] == "failed" {
            rows.append(&hint("Image generation failed"));
        } else {
            self.saved(rows, string(&item["id"]), 0, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_references_stay_in_prose_and_keep_their_destination() {
        let link = "[Parser](src/parser.rs:97:3)";
        let (body, assets) = links(Path::new("/work"), link);
        assert_eq!(body, link);
        assert!(assets.is_empty());
        assert_eq!(source_line("src/parser.rs:97:3"), Some(97));
        assert_eq!(source_line("sandbox:/src/parser.rs:97"), Some(97));
        assert_eq!(source_line("src/parser.rs#L22-L23"), Some(22));
        assert_eq!(source_line("src/parser.rs#L0"), None);
        assert_eq!(source_line("src/parser.rs#topic"), None);
    }

    #[test]
    fn markdown_and_html_identify_only_local_targets() {
        let cwd = Path::new("/demo");
        let (body, assets) = links(
            cwd,
            "[Report](reports/Dec%20(2).odt) ![Plot](file:///tmp/plot.png) <img src='view.jpg'>",
        );
        assert!(body.contains("Report"));
        assert_eq!(
            assets,
            vec![
                ("Report".into(), PathBuf::from("/demo/reports/Dec (2).odt")),
                ("Plot".into(), PathBuf::from("/tmp/plot.png")),
                (String::new(), PathBuf::from("/demo/view.jpg"))
            ]
        );
        assert_eq!(links(cwd, "`./track.mp3` and /tmp/clip.webm").1.len(), 2);
        for address in [
            "file://other/image.png",
            "../other.jpg",
            "..%2fother.jpg",
            "https://example.org/a.png",
            "//host/film.avi",
            "javascript:void(0)",
            "%00foo.png",
        ] {
            assert!(local(cwd, address).is_none());
        }
        let (_, paths) = links(
            cwd,
            "![Plot](https://example.org/demo.png) <img src='https://example.org/img.jpg'>",
        );
        assert!(paths.is_empty());
        for text in [
            "[Caption /tmp/test.png here](https://site.test/a(b)/?x=3&y=4)",
            "`[test](demo.jpg)`",
            "[P1] Correct the test — /demo/src/main.rs:76-85",
        ] {
            let (body, assets) = links(cwd, text);
            assert_eq!(body, text);
            assert!(assets.is_empty(), "{text}: {assets:?}");
        }
    }
    #[test]
    fn inline_data_roundtrip_excludes_external_content() {
        let bytes = include_bytes!("../art/press_mast.png");
        let encoded = format!("data:image/png;base64,{}", glib::base64_encode(bytes));
        let input = image_data(&encoded).unwrap();
        assert_eq!(input, bytes);
        assert!(decode(b"<svg></svg>", false).is_none());
        assert!(image_data("https://example.org/test.png").is_none());
        assert!(image_data("data:text/html;base64,YQ==").is_none());
    }
}
