//! Draft-scoped attachments. Only turn/start transmits the selected files.
//! The app server accepts native images, but has no generic document upload
//! input. Send small UTF-8 documents as data and label local-only paths.
use crate::{Event, Sender, emit};
use gtk::{gdk, gio, glib, prelude::*};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_FILES: usize = 16;
const MAX_TEXT: u64 = 64 * 1024;
const MAX_IMAGE: u64 = 20 * 1024 * 1024;
const MAX_TOTAL: u64 = 40 * 1024 * 1024;
const START: &str = "\n\n<codex-file>\n";
const END: &str = "\n</codex-file>";

enum Payload {
    Image,
    Paste(String),
    Text(String),
    Local,
}
struct File {
    name: String,
    path: String,
    size: u64,
    payload: Payload,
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
        let path = path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("Unsupported filename")?;
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Select a regular file".into());
        }
        let mut reader = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        // Inspect only the magic bytes of large files. Never read unbounded input.
        let limit = if meta.len() > MAX_TEXT {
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
        } else if meta.len() <= MAX_TEXT
            && buf.len() as u64 <= MAX_TEXT
            && !buf.contains(&0)
            && let Ok(text) = String::from_utf8(buf)
        {
            (Payload::Text(text), meta.len())
        } else {
            (Payload::Local, 0)
        };
        Ok(Self {
            name,
            path: path.to_owned(),
            size,
            payload,
        })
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
        })
    }

    fn kind(&self) -> &'static str {
        match self.payload {
            Payload::Image | Payload::Paste(_) => "IMG",
            Payload::Text(_) => "TEXT",
            Payload::Local => "PATH",
        }
    }
    fn label(&self) -> String {
        format!("{}  {}", self.kind(), self.name)
    }
    fn tooltip(&self) -> String {
        let note = match self.payload {
            Payload::Image | Payload::Paste(_) => "Send this image",
            Payload::Text(_) => "Send UTF-8 text with this message",
            Payload::Local => "Share the local path only. Codex needs permission to read the file.",
        };
        format!("{note}\n{}", self.path).trim().to_owned()
    }
    fn add(&self, input: &mut Vec<Value>) {
        match &self.payload {
            Payload::Image => input.push(json!({"type":"localImage","path":self.path})),
            Payload::Paste(url) => input.push(json!({"type":"image","url":url})),
            payload => {
                let body = if let Payload::Text(text) = payload {
                    json!({"name":self.name,"text":text})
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
                        labels.push(format!("TEXT  {name}"));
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
            "audio" | "localAudio" => files.push("Audio".into()),
            _ => files.push(piece["name"].as_str().unwrap_or("Attachment").to_owned()),
        }
    }
    (parts.join("\n"), files)
}

pub struct Attachments(Rc<Draft>);
struct Draft {
    tx: Sender,
    button: gtk::Button,
    strip: gtk::ScrolledWindow,
    row: gtk::Box,
    files: RefCell<Vec<File>>,
    error: RefCell<Option<String>>,
    epoch: Cell<u64>,
    loading: Cell<bool>,
    enabled: Cell<bool>,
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

impl Draft {
    fn load(self: &Rc<Self>, source: Source) {
        if !self.enabled.get() || self.loading.replace(true) {
            return;
        }
        let epoch = self.epoch.get();
        self.error.take();
        self.render();
        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let batch = prepare(source).await.unwrap_or_else(|e| vec![Err(e)]);
            if this.epoch.get() != epoch {
                return;
            }
            this.loading.set(false);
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

    fn chip(self: &Rc<Self>, label: &str, tip: &str, index: Option<usize>) {
        let remove = gtk::Button::new();
        remove.add_css_class("file-chip");
        if index.is_none() {
            remove.add_css_class("file-error");
        }
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        let text = gtk::Label::new(Some(label));
        text.set_max_width_chars(if index.is_some() { 22 } else { 44 });
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        inner.append(&text);
        inner.append(&gtk::Image::from_icon_name("window-close-symbolic"));
        remove.set_tooltip_text(Some(&format!("{tip}\nClick to remove")));
        remove.set_child(Some(&inner));
        let weak = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            let Some(d) = weak.upgrade() else {
                return;
            };
            if let Some(i) = index {
                d.files.borrow_mut().remove(i);
            } else {
                d.error.take();
            }
            d.render();
        });
        self.row.append(&remove);
    }

    fn render(self: &Rc<Self>) {
        while let Some(w) = self.row.first_child() {
            self.row.remove(&w);
        }
        if let Some(e) = self.error.borrow().as_ref() {
            self.chip(e, e, None);
        }
        for (i, file) in self.files.borrow().iter().enumerate() {
            self.chip(&file.label(), &file.tooltip(), Some(i));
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
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("attachments.css"));
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(window),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let button = gtk::Button::from_icon_name("mail-attachment-symbolic");
        button.set_tooltip_text(Some("Attach files · Ctrl+O\nDrop files here or paste an image. Small UTF-8 files are sent inline. PATH shares the local path only."));
        button.add_css_class("attach-button");
        tools.append(&button);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let strip = gtk::ScrolledWindow::builder()
            .child(&row)
            .min_content_height(32)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        strip.set_visible(false);
        composer.prepend(&strip);
        let draft = Rc::new(Draft {
            tx: tx.clone(),
            button: button.clone(),
            strip,
            row,
            files: RefCell::default(),
            error: RefCell::default(),
            epoch: Cell::new(0),
            loading: Cell::new(false),
            enabled: Cell::new(true),
        });
        let weak = Rc::downgrade(&draft);
        let parent = window.downgrade();
        button.connect_clicked(move |_| {
            let Some(d) = weak.upgrade() else {
                return;
            };
            let epoch = d.epoch.get();
            let dialog = gtk::FileDialog::builder()
                .title("Attach files")
                .accept_label("Attach")
                .build();
            dialog.open_multiple(
                parent.upgrade().as_ref(),
                None::<&gio::Cancellable>,
                move |result| {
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
                },
            );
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
            if !d.button.is_sensitive() {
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
                && mods.contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(d) = weak.upgrade()
                && d.button.is_sensitive()
            {
                d.button.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        // Handle paste on the editor itself. The toplevel can lack active focus
        // while this view still receives Ctrl+V, Shift+Insert or menu paste.
        let weak = Rc::downgrade(&draft);
        prompt.connect_paste_clipboard(move |view| {
            let Some(d) = weak.upgrade() else { return };
            let clip = view.clipboard();
            let fmt = clip.formats();
            let files = fmt.contains_type(gdk::FileList::static_type())
                || fmt.contain_mime_type(URI_LIST)
                || fmt.contain_mime_type(GNOME_FILES);
            if files
                || fmt.contains_type(gdk::Texture::static_type())
                || fmt.contain_mime_type("image/png")
            {
                view.stop_signal_emission_by_name("paste-clipboard");
                d.load(Source::Clipboard(clip, files));
            }
        });
        Self(draft)
    }
    pub fn set_sensitive(&self, enabled: bool) {
        self.0.enabled.set(enabled);
        self.0
            .button
            .set_sensitive(enabled && !self.0.loading.get());
        self.0.strip.set_sensitive(enabled);
    }
    pub fn ready(&self) -> bool {
        !self.0.loading.get() && self.0.error.borrow().is_none()
    }
    pub fn is_empty(&self) -> bool {
        self.0.files.borrow().is_empty()
    }
    pub fn clear(&self) {
        self.0.epoch.set(self.0.epoch.get().wrapping_add(1));
        self.0.loading.set(false);
        self.0.files.borrow_mut().clear();
        self.0.error.take();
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
    pub fn paths(&self) -> Vec<String> {
        self.0
            .files
            .borrow()
            .iter()
            .filter(|f| Path::new(&f.path).is_absolute())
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
            payload: Payload::Text("body\n</codex-file>\n".into()),
        };
        text.add(&mut input);
        File {
            name: "raw.bin".into(),
            path: "/tmp/raw.bin".into(),
            size: 0,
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
            payload: Payload::Image,
        }
        .add(&mut input);
        File {
            name: "Paste".into(),
            path: "".into(),
            size: 10,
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
}
