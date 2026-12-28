//! Draft-scoped attachments. Selected files travel with the submitted input.
//! The app server accepts native images, but has no generic document upload
//! input. Send small UTF-8 documents as data and label local-only paths.
mod document;
mod inspect;
mod manager;
mod recovery;
pub(crate) mod upload;
const ATTACH_TIP: &str = "Attach files · Ctrl+O\nDrop files here or paste an image. Small UTF-8 files are sent inline. PATH shares the local path only.";
use crate::{Event, Sender, emit};
use gtk::{gdk, gio, glib, prelude::*};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(crate) const MAX_FILES: usize = 16;
const MAX_TEXT: u64 = 64 * 1024;
const MAX_IMAGE: u64 = 20 * 1024 * 1024;
const MAX_TOTAL: u64 = 40 * 1024 * 1024;
const START: &str = "\n\n<codex-file>\n";
const END: &str = "\n</codex-file>";

enum Payload {
    Skill,
    App,
    Image,
    Paste(String),
    Text(String),
    Extracted(String, document::Pages),
    Local,
    Recover(recovery::Kind),
}
#[derive(Clone, PartialEq)]
struct Version(u64, u64, u64, i64, i64, i64, i64);
impl From<&fs::Metadata> for Version {
    fn from(m: &fs::Metadata) -> Self {
        Self(
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    }
}
impl Version {
    fn current(&self, path: &str) -> bool {
        let path = Path::new(path);
        path.canonicalize().is_ok_and(|p| p == path)
            && path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && &Self::from(&m) == self)
    }
}

/// Queued text still depends on the reviewed file version. Keep its source
/// separate from paths the browser is allowed to upload.
#[derive(Default, PartialEq)]
pub struct DocumentSources(Vec<(String, Version)>);
impl DocumentSources {
    pub fn current(&self) -> bool {
        self.0.iter().all(|(path, version)| version.current(path))
    }
}
struct File {
    name: String,
    path: String,
    size: u64,
    payload: Payload,
    version: Option<Version>,
    stale: bool,
}
fn filename(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("File")
}
impl File {
    fn load(path: PathBuf) -> Result<Self, String> {
        let path = fs::canonicalize(&path).map_err(|e| e.to_string())?;
        Self::reload(&path)
    }

    // Only the original explicit picker/drop may resolve a symlink.
    fn reload(path: &Path) -> Result<Self, String> {
        let (path, reader) = crate::explorer::Selection::for_path(path)?.open()?;
        Self::read(path, reader)
    }

    fn read(path: PathBuf, mut reader: fs::File) -> Result<Self, String> {
        let path = path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("Unsupported filename")?;
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Select a regular file".into());
        }
        let version = Version::from(&meta);
        if Version::from(&reader.metadata().map_err(|e| e.to_string())?) != version {
            return Err("File changed before opening it.".into());
        }
        let mut buf = Vec::new();
        // Inspect only the magic bytes of large files. Never read unbounded input.
        let document = document::supported(path);
        let limit = if meta.len() > MAX_TEXT || document {
            16
        } else {
            MAX_TEXT + 1
        };
        reader
            .by_ref()
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        let name = filename(path).to_owned();
        let image = buf.starts_with(b"\x89PNG\r\n\x1a\n")
            || buf.starts_with(&[255, 216, 255])
            || buf.starts_with(b"GIF89a")
            || buf.starts_with(b"GIF87a")
            || (buf.starts_with(b"RIFF") && buf.get(8..12) == Some(b"WEBP"));
        let (payload, size) = if image {
            if meta.len() > MAX_IMAGE {
                return Err("Image exceeds 20 MiB".into());
            }
            (Payload::Image, meta.len())
        } else if !document
            && !buf.starts_with(b"%PDF-")
            && meta.len() <= MAX_TEXT
            && buf.len() as u64 <= MAX_TEXT
            && !buf.contains(&0)
            && let Ok(text) = String::from_utf8(buf)
        {
            (Payload::Text(text), meta.len())
        } else {
            (Payload::Local, 0)
        };
        let file = Self {
            name,
            path: path.to_owned(),
            size,
            payload,
            version: Some(version),
            stale: false,
        };
        if !file.current() {
            return Err("File changed while reading it.".into());
        }
        Ok(file)
    }

    fn from_texture(texture: gdk::Texture) -> Result<Self, String> {
        if i64::from(texture.width()) * i64::from(texture.height()) > 32_000_000 {
            return Err("Image exceeds 32 megapixels".into());
        }
        let png = texture.save_to_png_bytes();
        let size = png.len() as u64;
        if size == 0 || size > MAX_IMAGE {
            return Err("Cannot attach PNG. Maximum size is 20 MiB.".into());
        }
        let uri = format!(
            "data:image/png;base64,{}",
            glib::base64_encode(png.as_ref())
        );
        Ok(Self {
            name: "Pasted image.png".into(),
            path: String::new(),
            size,
            payload: Payload::Paste(uri),
            version: None,
            stale: false,
        })
    }

    fn current(&self) -> bool {
        if matches!(self.payload, Payload::Recover(_)) {
            return false;
        }
        let Some(expected) = &self.version else {
            return self.path.is_empty() || matches!(self.payload, Payload::Skill | Payload::App);
        };
        expected.current(&self.path)
    }
    fn retained_bytes(&self) -> usize {
        self.name.len()
            + self.path.len()
            + match &self.payload {
                Payload::Text(s) | Payload::Extracted(s, _) | Payload::Paste(s) => s.len(),
                _ => 0,
            }
    }

    fn kind(&self) -> &'static str {
        match self.payload {
            Payload::Image | Payload::Paste(_) => "IMG",
            Payload::Text(_) | Payload::Extracted(..) => "TEXT",
            Payload::Local => "PATH",
            Payload::Skill => "SKILL",
            Payload::App => "APP",
            Payload::Recover(ref kind) => kind.label(),
        }
    }
    fn label(&self) -> String {
        if let Payload::Extracted(_, pages) = &self.payload {
            return pages.label(&self.name);
        }
        format!("{}  {}", self.kind(), self.name)
    }
    fn tooltip(&self) -> String {
        let note = match self.payload {
            Payload::Image | Payload::Paste(_) => "Send this image",
            Payload::Text(_) => "Send UTF-8 text with this message",
            Payload::Extracted(..) => {
                "Send reviewed document text. Click to inspect or switch to path only."
            }
            Payload::Local if document::supported(&self.path) => {
                "Share the path only. Click to extract and review document text."
            }
            Payload::Local => "Share the local path only. Codex needs permission to read the file.",
            Payload::Skill => "Use this installed skill for the message.",
            Payload::App => "Mention this connected app in the message.",
            Payload::Recover(_) => "Review this saved file before sending.",
        };
        format!("{note}\n{}", self.path).trim().to_owned()
    }
    fn add(&self, input: &mut Vec<Value>) {
        match &self.payload {
            Payload::Recover(_) => {}
            Payload::Skill => input.push(json!({"type":"skill","name":self.name,"path":self.path})),
            Payload::App => input.push(json!({"type":"mention","name":self.name,"path":self.path})),
            Payload::Image => input.push(json!({"type":"localImage","path":self.path})),
            Payload::Paste(url) => input.push(json!({"type":"image","url":url})),
            payload => {
                let body = if let Payload::Text(text) | Payload::Extracted(text, _) = payload {
                    let mut data = json!({"name":self.name,"text":text});
                    if let Payload::Extracted(_, pages) = payload
                        && let Some(s) = pages.selection()
                    {
                        data["pages"] = Value::String(s);
                    }
                    data
                } else {
                    json!({"localPath":self.path})
                };
                let data = format!("{START}{body}{END}");
                let mut s = input[0]["text"].as_str().unwrap_or_default().to_owned();
                let start = s.len();
                s.push_str(&data);
                let end = s.len();
                input[0]["text"] = Value::String(s);
                if let Some(spans) = input[0]["text_elements"].as_array_mut() {
                    spans.push(
                        json!({"byteRange":{"start":start,"end":end},"placeholder":self.label()}),
                    );
                }
            }
        }
    }
}

/// Recover only the labels of our trailing attachment records. In particular,
/// do not put image data URLs, long documents or base64 into the transcript.
pub fn history(content: &Value) -> (String, Vec<String>) {
    let mut parts = Vec::new();
    let mut files = Vec::new();
    for piece in content.as_array().into_iter().flatten() {
        match piece["type"].as_str().unwrap_or_default() {
            "text" => {
                let mut text = piece["text"].as_str().unwrap_or_default();
                let mut labels = Vec::new();
                while let Some((before, raw)) =
                    text.strip_suffix(END).and_then(|s| s.rsplit_once(START))
                    && let Ok(doc) = serde_json::from_str::<Value>(raw)
                {
                    if let Some(path) = doc["localPath"].as_str() {
                        labels.push(format!("PATH  {}", filename(path)));
                    } else if let Some(name) = doc["name"].as_str()
                        && doc["text"].is_string()
                    {
                        let pages = doc["pages"]
                            .as_str()
                            .and_then(|s| document::Pages::parse(s).ok())
                            .unwrap_or_default();
                        labels.push(pages.label(name));
                    } else {
                        break;
                    }
                    text = before;
                }
                files.extend(labels.into_iter().rev());
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            "localImage" => files.push(format!(
                "IMG  {}",
                filename(piece["path"].as_str().unwrap_or_default())
            )),
            "image" => files.push("IMG  Image".into()),
            "skill" => files.push(format!(
                "SKILL  {}",
                piece["name"].as_str().unwrap_or_default()
            )),
            "mention"
                if piece["path"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("app://")) =>
            {
                files.push(format!(
                    "APP  {}",
                    piece["name"].as_str().unwrap_or_default()
                ))
            }
            "mention" if crate::suggestions::inline(&parts, piece) => {}
            "audio" | "localAudio" => files.push("Audio".into()),
            _ => files.push(piece["name"].as_str().unwrap_or("Attachment").to_owned()),
        }
    }
    (parts.join("\n"), files)
}

#[derive(Clone)]
pub struct Attachments(Rc<Draft>);
/// Own the loaded contents while a composer is parked. No widget, clipboard,
/// file picker, permission, or pending operation is part of the snapshot.
#[derive(Default)]
pub struct Snapshot {
    files: Vec<File>,
    references: Vec<crate::suggestions::Reference>,
    error: Option<String>,
}
impl Snapshot {
    pub fn is_empty(&self) -> bool {
        // A failed attachment with no selected file is not an unsent draft.
        self.files.is_empty()
    }
}
struct Draft {
    tx: Sender,
    button: gtk::Button,
    strip: gtk::Box,
    manage: gtk::Button,
    row: gtk::Box,
    inspector: glib::WeakRef<gtk::Window>,
    files: RefCell<Vec<File>>,
    references: RefCell<Vec<crate::suggestions::Reference>>,
    error: RefCell<Option<String>>,
    epoch: Cell<u64>,
    loading: Cell<bool>,
    pasting: Cell<bool>,
    clipboard_revision: Cell<u64>,
    clipboard_signal: RefCell<Option<(gdk::Clipboard, glib::SignalHandlerId)>>,
    revision: Cell<u64>,
    enabled: Cell<bool>,
    web: Cell<bool>,
}
impl Drop for Draft {
    fn drop(&mut self) {
        if let Some((clipboard, id)) = self.clipboard_signal.take() {
            clipboard.disconnect(id);
        }
    }
}

enum Source {
    Files(Vec<gio::File>),
    Image(gdk::Texture),
    Clipboard(gdk::Clipboard, bool),
}
type Batch = Vec<Result<File, String>>;

const URI_LIST: &str = "text/uri-list";
const GNOME_FILES: &str = "x-special/gnome-copied-files";

fn uri_files(raw: &str) -> Result<Vec<gio::File>, String> {
    let files: Vec<_> = raw
        .trim_end_matches('\0')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#') && !matches!(*s, "copy" | "cut"))
        .map(gio::File::for_uri)
        .collect();
    if files.is_empty() {
        return Err("No clipboard files found.".into());
    }
    Ok(files)
}

async fn clipboard_files(clipboard: &gdk::Clipboard) -> Result<Vec<gio::File>, String> {
    let priority = glib::Priority::DEFAULT;
    if clipboard
        .formats()
        .contains_type(gdk::FileList::static_type())
        && let Ok(v) = clipboard
            .read_value_future(gdk::FileList::static_type(), priority)
            .await
        && let Ok(list) = v.get::<gdk::FileList>()
        && !list.files().is_empty()
    {
        return Ok(list.files());
    }
    let (stream, _) = clipboard
        .read_future(&[URI_LIST, GNOME_FILES], priority)
        .await
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    loop {
        let part = stream
            .read_bytes_future(8192, priority)
            .await
            .map_err(|e| e.to_string())?;
        if part.is_empty() {
            break;
        }
        bytes.extend_from_slice(part.as_ref());
        if bytes.len() > 256 * 1024 {
            return Err("Clipboard file list is too large.".into());
        }
    }
    uri_files(std::str::from_utf8(&bytes).map_err(|_| "Invalid clipboard file list.")?)
}

async fn prepare(source: Source) -> Result<Batch, String> {
    let source = match source {
        Source::Clipboard(clipboard, true) => Source::Files(clipboard_files(&clipboard).await?),
        Source::Clipboard(clipboard, false) => Source::Image(
            clipboard
                .read_texture_future()
                .await
                .map_err(|e| e.to_string())?
                .ok_or("No image on clipboard")?,
        ),
        src => src,
    };
    let job = match source {
        Source::Files(files) => {
            if files.len() > MAX_FILES {
                return Err("Select at most 16 files".into());
            }
            let paths: Vec<_> = files.iter().map(|f| f.path()).collect();
            gio::spawn_blocking(move || {
                paths
                    .into_iter()
                    .map(|path| {
                        let p = path.ok_or("Choose a local file")?;
                        let name = filename(&p.to_string_lossy()).to_owned();
                        File::load(p).map_err(|e| format!("{name} · {e}"))
                    })
                    .collect::<Batch>()
            })
        }
        Source::Image(image) => gio::spawn_blocking(move || vec![File::from_texture(image)]),
        Source::Clipboard(..) => unreachable!(),
    };
    job.await.map_err(|_| "Attachment could not be read".into())
}

fn read_workspace(files: Vec<crate::explorer::Selection>) -> Result<Vec<File>, String> {
    if files.is_empty() || files.len() > MAX_FILES {
        return Err("Select 1–16 files.".into());
    }
    files
        .into_iter()
        .map(|selection| {
            let path = selection.path();
            selection
                .open()
                .and_then(|(path, reader)| File::read(path, reader))
                .map_err(|e| format!("{} · {e}", filename(&path.to_string_lossy())))
        })
        .collect()
}

// Keep the checked group intact, including when a draft already contains
// an attachment or the remaining space changes while the worker is reading.
fn append_workspace(draft: &mut Vec<File>, files: Vec<File>) -> Result<usize, String> {
    let mut add = Vec::new();
    for file in files {
        if !draft.iter().chain(&add).any(|f| f.path == file.path) {
            add.push(file);
        }
    }
    if draft.len() + add.len() > MAX_FILES
        || draft.iter().chain(&add).map(|f| f.size).sum::<u64>() > MAX_TOTAL
    {
        return Err("Maximum 16 files and 40 MiB per message".into());
    }
    let n = add.len();
    draft.extend(add);
    Ok(n)
}

impl Draft {
    fn load(self: &Rc<Self>, source: Source) {
        if !self.enabled.get() || self.loading.replace(true) {
            return;
        }
        let epoch = self.epoch.get();
        let clipboard =
            matches!(source, Source::Clipboard(..)).then(|| self.clipboard_revision.get());
        self.error.take();
        self.render();
        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let batch = prepare(source).await.unwrap_or_else(|e| vec![Err(e)]);
            if this.epoch.get() != epoch {
                return;
            }
            this.loading.set(false);
            if clipboard.is_some_and(|n| n != this.clipboard_revision.get()) {
                this.error
                    .replace(Some("Clipboard changed. Paste the file again.".into()));
                this.render();
                return;
            }
            let mut list = this.files.borrow_mut();
            for entry in batch {
                let file = match entry {
                    Ok(file) => file,
                    Err(e) => {
                        this.error.replace(Some(e));
                        continue;
                    }
                };
                if list
                    .iter()
                    .any(|old| !file.path.is_empty() && old.path == file.path)
                {
                    continue;
                }
                if list.len() >= MAX_FILES
                    || list.iter().map(|f| f.size).sum::<u64>() + file.size > MAX_TOTAL
                {
                    this.error
                        .replace(Some("Maximum 16 files and 40 MiB per message".into()));
                    break;
                }
                list.push(file);
            }
            drop(list);
            this.render();
        });
    }

    // GTK's default asynchronous paste targets the same TextBuffer even if
    // another chat has since claimed the composer. Validate ownership and
    // selection before making the paste one undoable edit.
    fn paste_text(self: &Rc<Self>, view: &gtk::TextView, clipboard: gdk::Clipboard) {
        if !view.is_editable() || self.pasting.replace(true) {
            return;
        }
        let owner = self.epoch.get();
        let revision = self.revision.get();
        let clip = self.clipboard_revision.get();
        let position = |b: &gtk::TextBuffer| {
            (
                b.cursor_position(),
                b.iter_at_mark(&b.selection_bound()).offset(),
            )
        };
        let initial = position(&view.buffer());
        let weak = Rc::downgrade(self);
        let view = view.downgrade();
        emit(&self.tx, Event::Edit);
        glib::MainContext::default().spawn_local(async move {
            let result = clipboard.read_text_future().await;
            let Some(d) = weak.upgrade() else { return };
            if owner != d.epoch.get() {
                return;
            }
            d.pasting.set(false);
            emit(&d.tx, Event::Edit);
            if let Some(view) = view.upgrade()
                && view.is_editable()
                && revision == d.revision.get()
                && clip == d.clipboard_revision.get()
                && initial == position(&view.buffer())
                && let Ok(Some(text)) = result
                && !text.is_empty()
            {
                let b = view.buffer();
                b.begin_user_action();
                b.delete_selection(true, true);
                b.insert_at_cursor(&text);
                b.end_user_action();
                view.scroll_mark_onscreen(&b.get_insert());
            }
        });
    }

    fn chip(self: &Rc<Self>, label: &str, tip: &str, index: Option<usize>) {
        let chip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        chip.add_css_class("file-chip");
        let text = gtk::Label::new(Some(label));
        text.set_max_width_chars(if index.is_some() { 22 } else { 44 });
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        if let Some(i) = index {
            let inspect = gtk::Button::new();
            inspect.set_child(Some(&text));
            inspect.set_tooltip_text(Some(&format!("{tip}\nInspect attachment")));
            let weak = Rc::downgrade(self);
            inspect.connect_clicked(move |b| {
                if b.is_mapped()
                    && let Some(d) = weak.upgrade()
                {
                    d.inspect(i);
                }
            });
            chip.append(&inspect);
        } else {
            chip.add_css_class("file-error");
            text.set_margin_start(6);
            text.set_tooltip_text(Some(tip));
            chip.append(&text);
        }
        let remove = crate::icons::button("window-close-symbolic");
        remove.add_css_class("file-remove");
        let title = index.map_or_else(
            || "Dismiss error".to_string(),
            |_| format!("Remove {label}"),
        );
        remove.set_tooltip_text(Some(&title));
        remove.update_property(&[gtk::accessible::Property::Label(&title)]);
        let weak = Rc::downgrade(self);
        let owner = self.epoch.get();
        remove.connect_clicked(move |_| {
            let Some(d) = weak.upgrade() else {
                return;
            };
            if d.epoch.get() != owner || !d.enabled.get() {
                return;
            }
            if let Some(i) = index {
                let mut files = d.files.borrow_mut();
                if i >= files.len() {
                    return;
                }
                files.remove(i);
            } else {
                d.error.take();
            }
            d.render();
        });
        chip.append(&remove);
        self.row.append(&chip);
    }

    fn render(self: &Rc<Self>) {
        if let Some(inspector) = self.inspector.upgrade() {
            inspector.close();
        }
        self.render_strip();
    }
    fn render_strip(self: &Rc<Self>) {
        let n = self.files.borrow().len();
        self.manage.set_visible(n > 1);
        self.manage.set_sensitive(!self.loading.get());
        if n > 1 {
            self.manage.set_label(&format!("{n} ITEMS  ›"));
        }
        while let Some(w) = self.row.first_child() {
            self.row.remove(&w);
        }
        if let Some(e) = self.error.borrow().as_ref() {
            self.chip(e, e, None);
        }
        for (i, file) in self.files.borrow().iter().enumerate() {
            if file.stale {
                if matches!(file.payload, Payload::Recover(_)) {
                    self.chip(&format!("Review · {}", file.name), &file.tooltip(), Some(i));
                } else {
                    self.chip(
                        &format!("Changed · {}", file.name),
                        "Review the updated file or remove the attachment",
                        Some(i),
                    );
                }
                if let Some(chip) = self.row.last_child() {
                    chip.add_css_class("file-error");
                }
            } else if self.web.get() {
                let size = file.version.as_ref().map_or(file.size, |v| v.2);
                self.chip(
                    &format!("UPLOAD  {}", file.name),
                    &format!(
                        "Send the complete file to ChatGPT  ·  {}\n{}",
                        glib::format_size_full(size, glib::FormatSizeFlags::IEC_UNITS),
                        file.path
                    ),
                    Some(i),
                );
            } else {
                self.chip(&file.label(), &file.tooltip(), Some(i));
            }
        }
        if self.loading.get() {
            self.row.append(&gtk::Label::new(Some("Reading files…")));
        }
        self.strip.set_visible(self.row.first_child().is_some());
        self.button
            .set_sensitive(self.enabled.get() && !self.loading.get());
        emit(&self.tx, Event::Edit);
    }
}
impl Attachments {
    pub fn new(
        window: &gtk::ApplicationWindow,
        composer: &gtk::Box,
        tools: &gtk::Box,
        prompt: &gtk::TextView,
        tx: &Sender,
    ) -> Self {
        thread_local! {
            static STYLED:RefCell<Vec<glib::WeakRef<gdk::Display>>> = const { RefCell::new(Vec::new()) };
        }
        let display = gtk::prelude::WidgetExt::display(window);
        STYLED.with_borrow_mut(|displays| {
            displays.retain(|d| d.upgrade().is_some());
            if displays
                .iter()
                .any(|d| d.upgrade().as_ref() == Some(&display))
            {
                return;
            }
            let css = gtk::CssProvider::new();
            css.load_from_string(include_str!("attachments.css"));
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            displays.push(display.downgrade());
        });
        let button = gtk::Button::new();
        crate::press::tool(&button, &crate::icons::icon("mail-attachment-symbolic"));
        button.set_tooltip_text(Some(ATTACH_TIP));
        tools.append(&button);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let chips = gtk::ScrolledWindow::builder()
            .child(&row)
            .hexpand(true)
            .min_content_height(32)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let manage = gtk::Button::new();
        manage.add_css_class("attachment-count");
        manage.set_tooltip_text(Some("Manage draft attachments  ·  Alt O"));
        manage.update_property(&[gtk::accessible::Property::Label("Manage draft attachments")]);
        strip.append(&chips);
        strip.append(&manage);
        strip.set_visible(false);
        composer.prepend(&strip);
        let draft = Rc::new(Draft {
            tx: tx.clone(),
            button: button.clone(),
            strip,
            manage,
            row,
            inspector: glib::WeakRef::new(),
            files: RefCell::default(),
            references: RefCell::default(),
            error: RefCell::default(),
            epoch: Cell::new(0),
            loading: Cell::new(false),
            pasting: Cell::new(false),
            clipboard_revision: Cell::new(0),
            clipboard_signal: RefCell::default(),
            revision: Cell::new(0),
            enabled: Cell::new(true),
            web: Cell::new(false),
        });
        let weak = Rc::downgrade(&draft);
        draft.manage.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.manage_files();
            }
        });
        let weak = Rc::downgrade(&draft);
        draft.strip.connect_unmap(move |_| {
            if let Some(d) = weak.upgrade()
                && let Some(w) = d.inspector.upgrade()
            {
                w.close();
            }
        });
        let weak = Rc::downgrade(&draft);
        let clipboard = prompt.clipboard();
        let id = clipboard.connect_changed(move |_| {
            if let Some(d) = weak.upgrade() {
                d.clipboard_revision
                    .set(d.clipboard_revision.get().wrapping_add(1));
            }
        });
        draft.clipboard_signal.replace(Some((clipboard, id)));
        let weak = Rc::downgrade(&draft);
        prompt.buffer().connect_changed(move |_| {
            if let Some(d) = weak.upgrade() {
                d.revision.set(d.revision.get().wrapping_add(1));
            }
        });
        let weak = Rc::downgrade(&draft);
        button.connect_clicked(move |button| {
            let Some(parent) = button.root().and_downcast::<gtk::ApplicationWindow>() else {
                return;
            };
            let Some(d) = weak.upgrade() else {
                return;
            };
            let epoch = d.epoch.get();
            let dialog = gtk::FileDialog::builder()
                .title("Attach files")
                .accept_label("Attach")
                .build();
            dialog.open_multiple(Some(&parent), None::<&gio::Cancellable>, move |result| {
                if d.epoch.get() != epoch {
                    return;
                }
                match result {
                    Ok(model) => d.load(Source::Files(
                        (0..model.n_items())
                            .filter_map(|i| model.item(i)?.downcast::<gio::File>().ok())
                            .collect(),
                    )),
                    Err(e)
                        if e.matches(gtk::DialogError::Dismissed)
                            || e.matches(gtk::DialogError::Cancelled) => {}
                    Err(e) => {
                        d.error.replace(Some(e.to_string()));
                        d.render();
                    }
                }
            });
        });
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop.set_types(&[
            gdk::FileList::static_type(),
            gio::File::static_type(),
            gdk::Texture::static_type(),
        ]);
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&draft);
        drop.connect_drop(move |_, v, _, _| {
            let Some(d) = weak.upgrade() else {
                return false;
            };
            if !d.button.is_mapped() || !d.button.is_sensitive() {
                return false;
            }
            if let Ok(files) = v.get::<gdk::FileList>() {
                d.load(Source::Files(files.files()));
            } else if let Ok(file) = v.get::<gio::File>() {
                d.load(Source::Files(vec![file]));
            } else if let Ok(image) = v.get::<gdk::Texture>() {
                d.load(Source::Image(image));
            } else {
                return false;
            }
            true
        });
        composer.add_controller(drop);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&draft);
        keys.connect_key_pressed(move |_, key, _, mods| {
            if key == gdk::Key::o
                && mods.contains(gdk::ModifierType::ALT_MASK)
                && !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SUPER_MASK)
                && let Some(d) = weak.upgrade()
                && d.strip.is_mapped()
                && !d.files.borrow().is_empty()
            {
                d.manage_files();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::o
                && mods.contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(d) = weak.upgrade()
                && d.button.is_mapped()
                && d.button.is_sensitive()
            {
                d.button.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        crate::ui::Page::bind_window_keys(&button, keys);
        // Handle paste on the editor itself. The toplevel can lack active focus
        // while this view still receives Ctrl+V, Shift+Insert or menu paste.
        let weak = Rc::downgrade(&draft);
        prompt.connect_paste_clipboard(move |view| {
            let Some(d) = weak.upgrade() else { return };
            view.stop_signal_emission_by_name("paste-clipboard");
            if !view.is_editable() {
                return;
            }
            let clip = view.clipboard();
            let fmt = clip.formats();
            let files = fmt.contains_type(gdk::FileList::static_type())
                || fmt.contain_mime_type(URI_LIST)
                || fmt.contain_mime_type(GNOME_FILES);
            if files
                || fmt.contains_type(gdk::Texture::static_type())
                || fmt.contain_mime_type("image/png")
            {
                d.load(Source::Clipboard(clip, files));
            } else {
                d.paste_text(view, clip);
            }
        });
        Self(draft)
    }
    pub fn workspace(&self, request: crate::explorer::Request) {
        let draft = self.0.clone();
        let crate::explorer::Request { files, reply } = request;
        if !draft.enabled.get() || self.pending() {
            let _ = reply.send(Err("Composer busy. Try again.".into()));
            return;
        }
        let epoch = draft.epoch.get();
        draft.loading.set(true);
        draft.error.take();
        draft.render();
        glib::MainContext::default().spawn_local(async move {
            let batch = gio::spawn_blocking(move || read_workspace(files)).await;
            if draft.epoch.get() != epoch {
                return;
            }
            draft.loading.set(false);
            let result = batch
                .unwrap_or_else(|_| Err("Could not read the selected files.".into()))
                .and_then(|files| append_workspace(&mut draft.files.borrow_mut(), files));
            if let Err(e) = &result {
                draft.error.replace(Some(e.clone()));
            }
            draft.render();
            let _ = reply.send(result);
        });
    }
    pub fn skill(&self, name: &str, path: &str) -> bool {
        self.tag(name, path, Payload::Skill)
    }
    pub fn app(&self, name: &str, id: &str) -> bool {
        self.tag(name, &format!("app://{id}"), Payload::App)
    }
    fn tag(&self, name: &str, path: &str, payload: Payload) -> bool {
        if !self.0.enabled.get() || self.pending() {
            return false;
        }
        let mut files = self.0.files.borrow_mut();
        if files
            .iter()
            .any(|f| matches!(f.payload, Payload::Skill | Payload::App) && f.path == path)
        {
            return true;
        }
        if files.len() >= MAX_FILES {
            drop(files);
            self.0
                .error
                .replace(Some("Maximum 16 attachments per message".into()));
            self.0.render();
            return false;
        }
        files.push(File {
            name: name.into(),
            path: path.into(),
            size: 0,
            payload,
            version: None,
            stale: false,
        });
        drop(files);
        self.0.render();
        true
    }
    pub fn reference(&self, reference: crate::suggestions::Reference) {
        let mut refs = self.0.references.borrow_mut();
        refs.retain(|r| r != &reference);
        if refs.len() >= 32 {
            refs.remove(0);
        }
        refs.push(reference);
    }
    pub fn references(&self, root: &str) -> Vec<crate::suggestions::Reference> {
        self.0
            .references
            .borrow()
            .iter()
            .filter(|r| r.root == root)
            .cloned()
            .collect()
    }
    pub fn set_sensitive(&self, enabled: bool) {
        self.0.enabled.set(enabled);
        self.0
            .button
            .set_sensitive(enabled && !self.0.loading.get());
        self.0.strip.set_sensitive(enabled);
    }
    pub fn ready(&self) -> bool {
        !self.pending()
            && self.0.error.borrow().is_none()
            && !self.0.files.borrow().iter().any(|f| f.stale)
    }
    pub fn pending(&self) -> bool {
        self.0.loading.get() || self.0.pasting.get()
    }
    // Only the original single-file upload can be retried remotely.
    pub(crate) fn phone_copy(&self) -> Option<Option<String>> {
        if !self.0.references.borrow().is_empty() {
            return None;
        }
        match self.0.files.borrow().as_slice() {
            [] => Some(None),
            [file] if !file.stale && file.current() => Some(Some(file.path.clone())),
            _ => None,
        }
    }
    pub(crate) fn phone_file(&self, path: &Path) -> Result<(), String> {
        let file = File::reload(path)?;
        self.0.files.borrow_mut().push(file);
        self.0.render();
        Ok(())
    }
    pub fn validate(&self) -> bool {
        if !self.ready() {
            return false;
        }
        self.mark_changed();
        if !self.ready() {
            self.0.render();
            return false;
        }
        true
    }
    fn mark_changed(&self) {
        for file in self.0.files.borrow_mut().iter_mut() {
            file.stale |= !file.current();
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.0.files.borrow().iter().map(File::retained_bytes).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.0.files.borrow().is_empty()
    }
    pub fn clear(&self) {
        self.take();
    }
    pub fn take(&self) -> Snapshot {
        self.0.epoch.set(self.0.epoch.get().wrapping_add(1));
        self.0.loading.set(false);
        self.0.pasting.set(false);
        let snapshot = Snapshot {
            files: self.0.files.take(),
            references: self.0.references.take(),
            error: self.0.error.take(),
        };
        self.0.render();
        snapshot
    }
    pub fn restore(&self, snapshot: Snapshot) {
        self.0.epoch.set(self.0.epoch.get().wrapping_add(1));
        self.0.loading.set(false);
        self.0.pasting.set(false);
        self.0.files.replace(snapshot.files);
        self.0.references.replace(snapshot.references);
        self.0.error.replace(snapshot.error);
        self.mark_changed();
        self.0.render();
    }
    pub fn labels(&self) -> Vec<String> {
        self.0.files.borrow().iter().map(File::label).collect()
    }
    pub fn pasted(&self) -> Vec<String> {
        self.0
            .files
            .borrow()
            .iter()
            .filter_map(|f| match &f.payload {
                Payload::Paste(url) => Some(url.clone()),
                _ => None,
            })
            .collect()
    }
    pub fn document_sources(&self) -> DocumentSources {
        DocumentSources(
            self.0
                .files
                .borrow()
                .iter()
                .filter(|file| matches!(file.payload, Payload::Extracted(..)))
                .filter_map(|file| Some((file.path.clone(), file.version.clone()?)))
                .collect(),
        )
    }
    pub fn paths(&self) -> Vec<String> {
        self.0
            .files
            .borrow()
            .iter()
            .filter(|f| {
                // Choosing text never grants the browser the original document.
                !matches!(
                    f.payload,
                    Payload::Skill | Payload::App | Payload::Extracted(..)
                ) && Path::new(&f.path).is_absolute()
                    && !f.stale
                    && f.current()
            })
            .map(|f| f.path.clone())
            .collect()
    }
    pub fn append_to(&self, args: &mut Value) {
        if let Some(input) = args["input"].as_array_mut().filter(|a| !a.is_empty()) {
            for file in self.0.files.borrow().iter() {
                file.add(input);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_batch_deduplicates_and_fits_as_a_whole() {
        let file = |n: usize, size| File {
            name: n.to_string(),
            path: format!("/workspace/{n}"),
            payload: Payload::Image,
            size,
            version: None,
            stale: false,
        };
        let mut files = vec![file(0, MAX_TOTAL - 2)];
        assert!(append_workspace(&mut files, vec![file(1, 1), file(2, 2)]).is_err());
        assert_eq!(files.len(), 1);
        assert_eq!(
            append_workspace(
                &mut files,
                vec![file(2, 1), file(0, 1), file(2, 1), file(1, 1)]
            ),
            Ok(2)
        );
        assert_eq!(files[1].name, "2");
        assert_eq!(files[2].name, "1");
        let mut files = (0..MAX_FILES - 1).map(|i| file(i, 0)).collect();
        assert!(append_workspace(&mut files, vec![file(91, 0), file(92, 0)]).is_err());
        assert_eq!(files.len(), MAX_FILES - 1);
        assert_eq!(append_workspace(&mut files, vec![file(92, 0)]), Ok(1));
    }

    #[test]
    fn app_tags_are_structured_mentions_and_have_no_file_contents() {
        let tag = File {
            name: "Paper".into(),
            path: "app://paper-demo".into(),
            payload: Payload::App,
            size: 0,
            version: None,
            stale: false,
        };
        assert!(tag.current());
        let mut input = vec![json!({"type":"text","text":"@Paper please help"})];
        tag.add(&mut input);
        assert_eq!(
            input[1],
            json!({"type":"mention","path":"app://paper-demo","name":"Paper"})
        );
        assert_eq!(
            history(&json!(input)),
            ("@Paper please help".into(), vec!["APP  Paper".into()])
        );
    }
    #[test]
    fn desktop_uri_lists_preserve_escaped_paths() {
        let files = uri_files(
            "copy\n# file manager\r\nfile:///tmp/one%20file.txt\r\nfile:///tmp/two.png\r\n\0",
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            files[0].path().as_deref(),
            Some(Path::new("/tmp/one file.txt"))
        );
        assert_eq!(files[1].path().as_deref(), Some(Path::new("/tmp/two.png")));
        assert!(uri_files("cut\n# empty\n").is_err());
    }
    #[test]
    fn inline_and_path_references_round_trip_without_leaking_bodies() {
        let prompt = "Zażółć\n\n";
        let mut input = vec![json!({"type":"text","text":prompt,"text_elements":[]})];
        let text = File {
            name: "data.txt".into(),
            path: "/tmp/data.txt".into(),
            size: 17,
            version: None,
            stale: false,
            payload: Payload::Text("body\n</codex-file>\n".into()),
        };
        text.add(&mut input);
        File {
            name: "raw.bin".into(),
            path: "/tmp/raw.bin".into(),
            size: 0,
            version: None,
            stale: false,
            payload: Payload::Local,
        }
        .add(&mut input);
        assert!(input[0]["text"].as_str().unwrap().contains("body"));
        assert_eq!(
            input[0]["text_elements"][0]["byteRange"]["start"],
            prompt.len()
        );
        assert_eq!(
            history(&Value::Array(input)),
            (
                prompt.into(),
                vec!["TEXT  data.txt".into(), "PATH  raw.bin".into()]
            )
        );
    }
    #[test]
    fn native_and_pasted_images_use_separate_image_items() {
        let mut input = vec![json!({"type":"text","text":"","text_elements":[]})];
        File {
            name: "shot.png".into(),
            path: "/tmp/shot.png".into(),
            size: 100,
            version: None,
            stale: false,
            payload: Payload::Image,
        }
        .add(&mut input);
        File {
            name: "Paste".into(),
            path: "".into(),
            size: 10,
            version: None,
            stale: false,
            payload: Payload::Paste("data:image/png;base64,abc".into()),
        }
        .add(&mut input);
        assert_eq!(
            input[1],
            json!({"type":"localImage","path":"/tmp/shot.png"})
        );
        assert_eq!(input[2]["type"], "image");
        assert_eq!(
            history(&Value::Array(input)),
            ("".into(), vec!["IMG  shot.png".into(), "IMG  Image".into()])
        );
    }
    #[test]
    fn rejects_directories_and_devices() {
        assert!(File::load(PathBuf::from(".")).is_err());
        assert!(File::load(PathBuf::from("/dev/null")).is_err());
    }
    #[test]
    fn file_snapshot_rejects_replaced_or_missing_paths() {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let path =
            std::env::temp_dir().join(format!("codex-native-draft-{}", glib::uuid_string_random()));
        let mut writer = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        writer.write_all(b"draft fixture").unwrap();
        let held = File::load(path.clone()).unwrap();
        assert!(held.current());
        writer.write_all(b" has changed").unwrap();
        assert!(!held.current());
        fs::remove_file(path).unwrap();
        assert!(!held.current());
    }
}
