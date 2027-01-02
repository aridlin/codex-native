//! Local read-only preview and independent, in-memory canvases. No document is
//! executed. All converters consume an open file descriptor, never a shell or
//! a filename interpreted as a command, URL, wildcard or archive destination.
mod canvas;
mod image;
mod markdown;
mod office;
mod pdf;
mod quote;
pub(crate) use image::image_format;
mod search;
mod sheet;
use crate::{explorer, patch, press, ui};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
pub(crate) use search::has_search_focus;
use std::{
    cell::{Cell, RefCell},
    fs::{File, OpenOptions},
    io::{Read, Seek},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};

const TEXT_MAX: usize = 512 * 1024;
const MB: usize = 1024 * 1024;
enum Page {
    Text(String, String, Option<sheet::Parsed>),
    Document(office::Document),
    Workbook(sheet::workbook::Book),
    Pdf(Vec<u8>, u32, pdf::Source),
    Image(image::Raster, image::Original),
}

fn bounded(mut input: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("File is too large to preview here.".into());
    }
    Ok(bytes)
}

pub(crate) fn run(
    file: &mut File,
    program: &str,
    args: &[&str],
    limit: usize,
) -> Result<Vec<u8>, String> {
    file.rewind().map_err(|e| e.to_string())?;
    convert(
        Stdio::from(file.try_clone().map_err(|e| e.to_string())?),
        program,
        args,
        limit,
    )
}

fn convert(input: Stdio, program: &str, args: &[&str], limit: usize) -> Result<Vec<u8>, String> {
    let mut proc = Command::new("/usr/bin/timeout")
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .env("MAGICK_THREAD_LIMIT", "1")
        .env("OMP_NUM_THREADS", "1")
        .args([
            "-k",
            "1",
            "12",
            "/usr/bin/prlimit",
            "--as=536870912",
            "--cpu=9",
            "--fsize=12582912",
            "--core=0",
            "--",
            program,
        ])
        .args(args)
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = bounded(proc.stdout.take().unwrap(), limit);
    let status = proc.wait().map_err(|e| e.to_string())?;
    let bytes = out?;
    if status.success() && !bytes.is_empty() {
        Ok(bytes)
    } else {
        Err(format!(
            "Preview unavailable. Check {program} and the file format."
        ))
    }
}

// Text-only extraction from document paragraphs, without resolving any URLs,
// instructions, DTDs or entities outside XML's literal character references.
fn entities(text: &str, out: &mut String) {
    let mut parts = text.split('&');
    out.push_str(parts.next().unwrap_or_default());
    for tail in parts {
        let Some((id, rest)) = tail.split_once(';') else {
            out.push('&');
            out.push_str(tail);
            continue;
        };
        let ch = match id {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if id.starts_with("#x") => u32::from_str_radix(&id[2..], 16)
                .ok()
                .and_then(char::from_u32),
            _ => id
                .strip_prefix('#')
                .and_then(|n| n.parse().ok())
                .and_then(char::from_u32),
        };
        out.push(ch.filter(|c| *c != '\0').unwrap_or('�'));
        out.push_str(rest);
    }
}
pub(crate) fn office_text(bytes: &[u8]) -> Result<String, String> {
    let xml = std::str::from_utf8(bytes).map_err(|_| "Unreadable office document.")?;
    if xml.contains("<!DOCTYPE") {
        return Err("Document declarations are unsupported.".into());
    }
    let mut out = String::new();
    let mut inside = false;
    for part in xml.split('<').skip(1) {
        let Some((tag, body)) = part.split_once('>') else {
            continue;
        };
        let name = tag.split_ascii_whitespace().next().unwrap_or_default();
        match name.trim_end_matches('/') {
            "text:p" | "text:h" | "w:t" | "a:t" => inside = !tag.ends_with('/'),
            "/text:p" | "/text:h" | "/w:p" | "/a:p" => {
                inside = false;
                out.push('\n');
            }
            "/w:t" | "/a:t" => inside = false,
            "text:tab" | "w:tab" => out.push('\t'),
            "text:s" => out.push(' '),
            "text:line-break" | "w:br" => out.push('\n'),
            _ => {}
        }
        if inside {
            entities(body, &mut out);
        }
        if out.len() > TEXT_MAX {
            return Err("Document text exceeds the 512 KiB preview limit.".into());
        }
    }
    if out.trim().is_empty() {
        Err("No readable document text found.".into())
    } else {
        Ok(out)
    }
}

fn load(path: &Path, page: u32, workspace: Option<explorer::Selection>) -> Result<Page, String> {
    if !path.is_absolute() {
        return Err("Select a local file.".into());
    }
    // O_NONBLOCK prevents waiting on a named pipe presented as a file.
    let mut file = if let Some(choice) = workspace {
        choice.open()?.1
    } else {
        OpenOptions::new()
            .read(true)
            .custom_flags(0o4000)
            .open(path)
            .map_err(|e| e.to_string())?
    };
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Choose a regular file.".into());
    }
    if meta.len() > 128 * MB as u64 {
        return Err("File exceeds the 128 MiB preview limit.".into());
    }
    let mut sig = [0; 16];
    file.read(&mut sig).map_err(|e| e.to_string())?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if sig.starts_with(b"%PDF-") {
        let version = pdf::Version::from(&meta);
        let info = run(&mut file, "/usr/bin/pdfinfo", &["-"], 128 * 1024)?;
        let count = String::from_utf8_lossy(&info)
            .lines()
            .find_map(|s| s.strip_prefix("Pages:")?.trim().parse::<u32>().ok())
            .ok_or("Could not read PDF page count.")?;
        if page == 0 || page > count {
            return Err("Page unavailable.".into());
        }
        let n = page.to_string();
        let data = run(
            &mut file,
            "/usr/bin/pdftocairo",
            &[
                "-png",
                "-singlefile",
                "-scale-to",
                &pdf::EDGE.to_string(),
                "-f",
                &n,
                "-l",
                &n,
                "-",
                "-",
            ],
            12 * MB,
        )?;
        return Ok(Page::Pdf(data, count, pdf::Source::new(file, version)?));
    }
    if sig.starts_with(b"PK\x03\x04") {
        let part = match ext.as_str() {
            "xlsx" | "ods" => {
                return sheet::workbook::load(&mut file, ext == "ods").map(Page::Workbook);
            }
            "odt" | "odp" | "ott" => "content.xml",
            "docx" => "word/document.xml",
            "pptx" => "ppt/slides/slide*.xml",
            _ => return Err("No inline preview for this archive.".into()),
        };
        let xml = run(
            &mut file,
            "/usr/bin/unzip",
            &["-p", "/proc/self/fd/0", part],
            8 * MB,
        )?;
        let text = office_text(&xml)?;
        return Ok(match office::parse(&xml, &ext) {
            Some(rich) => Page::Document(office::Document { text, rich }),
            None => Page::Text(text, "Document text".into(), None),
        });
    }
    if let Some(format) = image_format(&sig) {
        file.rewind().map_err(|e| e.to_string())?;
        let version = pdf::Version::from(&meta);
        let raster = image::decode(file.try_clone().map_err(|e| e.to_string())?.into(), format)?;
        return Ok(Page::Image(
            raster,
            image::Original::local(file, version, format)?,
        ));
    }
    file.rewind().map_err(|e| e.to_string())?;
    let raw = bounded(file, TEXT_MAX)?;
    let s = String::from_utf8(raw)
        .ok()
        .filter(|s| !s.contains('\0'))
        .ok_or("No text preview available for this binary format.")?;
    let sheet = sheet::parse(&s, &ext);
    Ok(Page::Text(
        s,
        format!("UTF-8 · {} bytes", meta.len()),
        sheet,
    ))
}

fn file_name(language: &str) -> String {
    let l = language.trim().to_ascii_lowercase();
    let ext = match l.as_str() {
        "python" => "py",
        "rust" => "rs",
        "javascript" => "js",
        "typescript" => "ts",
        "markdown" => "md",
        "bash" | "shell" => "sh",
        "c++" => "cpp",
        "c#" => "cs",
        "text" | "plaintext" => "txt",
        v if (1..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric()) => v,
        _ => "txt",
    };
    format!("canvas.{ext}")
}

type Pane = Rc<State>;
#[derive(Clone)]
pub struct Preview(Pane);
struct State {
    window: glib::WeakRef<gtk::ApplicationWindow>,
    prompt: glib::WeakRef<gtk::TextView>,
    root: gtk::Box,
    heading: gtk::Label,
    name: gtk::Label,
    info: gtk::Label,
    status_row: gtk::Box,
    editor: gtk::TextView,
    search: search::Search,
    canvases: canvas::Documents,
    markdown: markdown::Markdown,
    office: office::Viewer,
    sheet: sheet::Sheet,
    scroll: gtk::ScrolledWindow,
    toolbar: gtk::Box,
    review: gtk::Box,
    shelf: gtk::Box,
    browser: RefCell<Option<Rc<explorer::Browser>>>,
    workspace_id: Cell<u64>,
    undo: gtk::Button,
    redo: gtk::Button,
    save: gtk::Button,
    copy: gtk::Button,
    pdf: pdf::Viewer,
    edit: gtk::Button,
    external: gtk::Button,
    files: gtk::Button,
    file: RefCell<Option<PathBuf>>,
    epoch: Cell<u64>,
    review_id: Cell<u64>,
    prompting: Cell<bool>,
    saving: Cell<bool>,
}
fn icon(name: &str, tip: &str) -> gtk::Button {
    let b = crate::icons::button(name);
    b.set_tooltip_text(Some(tip));
    b
}
fn action(label: &str) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), press::Style::Key);
    b
}
fn click(s: &Pane, b: &gtk::Button, op: impl Fn(&Pane) + 'static) {
    let weak = Rc::downgrade(s);
    b.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            op(&s)
        }
    });
}

fn watch_buffer(s: &Pane, buffer: &gtk::TextBuffer) {
    search::watch_buffer(s, buffer);
    let weak = Rc::downgrade(s);
    let timer = Rc::new(RefCell::new(None::<glib::SourceId>));
    buffer.connect_changed(move |buffer| {
        if let Some(id) = timer.borrow_mut().take() {
            id.remove();
        }
        let Some(pane) = weak.upgrade() else { return };
        if pane.editor.buffer() != *buffer {
            return;
        }
        let b = buffer;
        if b.char_count() == 0 || b.char_count() > 32768 {
            return;
        }
        let weak = weak.clone();
        let completed = timer.clone();
        let changed = buffer.downgrade();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            completed.borrow_mut().take();
            if let Some(pane) = weak.upgrade()
                && changed.upgrade().as_ref() == Some(&pane.editor.buffer())
            {
                crate::syntax::apply(&pane.editor.buffer(), &pane.name.text());
                pane.search.raise();
            }
        });
        timer.replace(Some(id));
    });
    for prop in ["can-undo", "can-redo"] {
        let weak = Rc::downgrade(s);
        buffer.connect_notify_local(Some(prop), move |_, _| {
            if let Some(s) = weak.upgrade() {
                s.update_actions();
            }
        });
    }
    let weak = Rc::downgrade(s);
    buffer.connect_modified_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            s.update_actions();
        }
    });
}

impl Preview {
    pub fn new(window: &gtk::ApplicationWindow) -> Self {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("preview.css"));
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(window),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
        let root = gtk::Box::new(V, 6);
        root.add_css_class("preview");
        root.set_visible(false);
        root.set_width_request(320);
        let top = gtk::Box::new(H, 6);
        let heading = ui::label("PREVIEW", "section");
        top.append(&heading);
        let name = ui::short("");
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        top.append(&name);
        let preview = gtk::TextBuffer::new(None);
        let canvases = canvas::Documents::new(&top, preview.clone());
        let close = icon("window-close-symbolic", "Hide panel");
        top.append(&close);
        root.append(&press::plate(&top, &top, press::Style::Field));
        let shelf = gtk::Box::new(V, 0);
        shelf.set_visible(false);
        root.append(&shelf);
        let review = gtk::Box::new(V, 0);
        review.set_visible(false);
        root.append(&review);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hexpand(true)
            .build();
        let editor = gtk::TextView::builder()
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(9)
            .right_margin(9)
            .top_margin(12)
            .bottom_margin(12)
            .build();
        preview.set_enable_undo(false);
        editor.set_buffer(Some(&preview));
        editor.set_editable(false);
        let search = search::Search::new(&editor);
        root.append(&search.bar);
        root.append(&scroll);
        let info = ui::short("");
        info.add_css_class("minor");
        let line = gtk::Box::new(H, 4);
        line.append(&info);
        let markdown = markdown::Markdown::new(&root, &line);
        let office = office::Viewer::new(&line);
        let sheet = sheet::Sheet::new(&root, &line);
        root.insert_child_after(&sheet.header, Some(&shelf));
        root.append(&line);
        let toolbar = gtk::Box::new(H, 4);
        let pdf = pdf::Viewer::new();
        line.append(&pdf.pages);
        line.append(&pdf.actions.row);
        toolbar.append(&pdf.tools);
        let undo = icon("edit-undo-symbolic", "Undo · Ctrl Z");
        let redo = icon("edit-redo-symbolic", "Redo · Ctrl Shift Z");
        let save = action("SAVE AS");
        let copy = icon("edit-copy-symbolic", "Copy text");
        let edit = action("EDIT COPY");
        let files = icon("folder-symbolic", "Open in Files");
        let external = icon("text-x-generic-symbolic", "Open externally…");
        let spacer = gtk::Box::new(H, 0);
        spacer.set_hexpand(true);
        for b in [&undo, &redo, &copy, &search.button] {
            toolbar.append(b);
        }
        let add = action("QUOTE");
        toolbar.append(&add);
        toolbar.append(&spacer);
        for b in [&files, &external, &edit, &save] {
            toolbar.append(b);
        }
        root.append(&toolbar);
        let s = Rc::new(State {
            window: window.downgrade(),
            prompt: glib::WeakRef::new(),
            root,
            heading,
            name,
            info,
            status_row: line,
            editor,
            search,
            canvases,
            markdown,
            office,
            sheet,
            scroll,
            toolbar,
            review,
            shelf,
            browser: RefCell::default(),
            workspace_id: Cell::new(0),
            undo,
            redo,
            save,
            copy,
            pdf,
            edit,
            external,
            files: files.clone(),
            file: RefCell::default(),
            epoch: Cell::new(0),
            review_id: Cell::new(0),
            prompting: Cell::new(false),
            saving: Cell::new(false),
        });
        search::connect(&s, window);
        pdf::connect(&s);
        quote::connect(&s, &add);
        click(&s, &close, |s| s.hide());
        click(&s, &s.undo, |s| s.editor.buffer().undo());
        click(&s, &s.redo, |s| s.editor.buffer().redo());
        click(&s, &s.copy, |s| {
            if let Some(view) = s.sheet.active() {
                view.copy();
                s.status("Selection copied");
            } else {
                s.editor.clipboard().set_text(&s.copy_text());
                s.status("Copied");
            }
        });
        click(&s, &s.edit, |s| {
            let ext = s
                .file
                .borrow()
                .as_ref()
                .and_then(|p| p.extension()?.to_str().map(str::to_owned))
                .unwrap_or_default();
            s.write_copy(
                if s.sheet.header.is_visible() {
                    "tsv"
                } else if matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "odt" | "ott" | "odp" | "docx" | "pptx"
                ) {
                    "txt"
                } else {
                    &ext
                },
                &s.copy_text(),
            );
        });
        click(&s, &s.save, |s| s.save_as());
        click(&s, &files, |s| {
            let Some(path) = s.file.borrow().clone() else {
                return;
            };
            let Ok(path) = std::path::absolute(path) else {
                s.status("Could not resolve the file path.");
                return;
            };
            // A running Files instance handles the selection in its tab bar.
            // On first launch Files also handles concurrent requests.
            if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
                && !dir.is_empty()
                && let Ok(channel) = std::os::unix::net::UnixDatagram::unbound()
                && channel.set_nonblocking(true).is_ok()
                && channel
                    .send_to(
                        path.as_os_str().as_encoded_bytes(),
                        PathBuf::from(dir).join("pl.aridlin.files.sock"),
                    )
                    .is_ok()
            {
                return;
            }
            let local = glib::home_dir().join(".local/bin/aridlin-files");
            let launcher = if local.is_file() {
                local
            } else {
                PathBuf::from("aridlin-files")
            };
            if let Err(error) = gio::Subprocess::newv(
                &[launcher.as_os_str(), path.as_os_str()],
                gio::SubprocessFlags::NONE,
            ) {
                s.status(&format!("Could not open Aridlin Files: {error}"));
            }
        });
        click(&s, &s.external, |s| {
            let Some(path) = s.file.borrow().clone() else {
                return;
            };
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
            launcher.set_always_ask(true);
            let owner = Rc::downgrade(s);
            launcher.launch(
                s.window.upgrade().as_ref(),
                None::<&gio::Cancellable>,
                move |result| {
                    if let Err(e) = result
                        && let Some(s) = owner.upgrade()
                    {
                        s.status(&e.to_string());
                    }
                },
            );
        });
        watch_buffer(&s, &s.editor.buffer());
        canvas::connect(&s);
        markdown::connect(&s);
        click(&s, &s.office.button, |s| s.switch_document());
        click(&s, &s.sheet.button, |s| s.toggle_sheet());
        let weak = Rc::downgrade(&s);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, k, _, mods| {
            if k == gdk::Key::s
                && mods.contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(s) = weak.upgrade()
                && s.editor.is_editable()
            {
                s.save_as();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        s.editor.add_controller(keys);
        let weak = Rc::downgrade(&s);
        window.connect_close_request(move |win| {
            weak.upgrade()
                .map_or(glib::Propagation::Proceed, |s| s.quit_canvases(win))
        });
        Self(s)
    }
    pub fn widget(&self) -> &gtk::Box {
        &self.0.root
    }
    pub fn bind_prompt(&self, prompt: &gtk::TextView) {
        self.0.prompt.set(Some(prompt));
    }
    pub fn reopen(&self) {
        self.0.reopen();
    }
    pub fn open(&self, path: PathBuf) {
        self.open_line(path, 0);
    }
    pub fn open_line(&self, path: PathBuf, line: usize) {
        self.0.guard(move |s| {
            s.clear_browser();
            s.file.replace(Some(path));
            s.render(None, line);
        });
    }
    pub fn image(&self, name: String, data: std::sync::Arc<[u8]>) {
        let ticket = self.0.workspace_id.get();
        self.0.guard(move |s| {
            if s.workspace_id.get() != ticket {
                return;
            }
            s.clear_browser();
            s.file.take();
            let epoch = s.prepare(&name, false);
            s.external.set_visible(false);
            s.editor.grab_focus();
            s.load_page(epoch, None, 0, true, move || {
                let raster = image::embedded(data.clone())?;
                Ok(Page::Image(raster, image::Original::embedded(data)?))
            });
        });
    }
    pub fn canvas(&self, language: String, text: String) {
        self.0.guard(move |s| s.write_canvas(&language, &text));
    }
    pub fn explore(&self, base: PathBuf, tx: &crate::Sender) {
        let tx = tx.clone();
        let ticket = self.0.workspace_id.get();
        self.0.guard(move |s| {
            if s.workspace_id.get() != ticket {
                return;
            }
            s.clear_browser();
            let weak = Rc::downgrade(s);
            let browser = explorer::Browser::new(base, tx, move |choice| {
                let Some(s) = weak.upgrade() else {
                    return;
                };
                if let Some(file) = choice {
                    s.file.replace(Some(file.path()));
                    s.render(None, file.line());
                } else {
                    s.folder();
                }
            });
            s.shelf.append(&browser.widget);
            s.shelf.set_visible(true);
            s.browser.replace(Some(browser.clone()));
            s.folder();
            browser.focus();
        });
    }
    pub fn leave_workspace(&self) {
        self.0.clear_browser();
    }
    pub fn accepts(&self, choice: &explorer::Selection) -> bool {
        self.0.root.is_visible()
            && self
                .0
                .browser
                .borrow()
                .as_ref()
                .is_some_and(|b| b.accepts(choice))
    }
    pub fn return_from_diff(&self) {
        if self.0.review.is_mapped() {
            self.0.hide();
        }
    }
    pub fn diff(&self, patch: String, comments: patch::Target) {
        let weak = Rc::downgrade(&self.0);
        let epoch = self.0.epoch.get();
        let request = self.0.review_id.get().wrapping_add(1);
        self.0.review_id.set(request);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || patch::Review::parse(patch))
                .await
                .unwrap_or(Err("Unable to prepare this review."));
            let Some(s) = weak
                .upgrade()
                .filter(|s| s.epoch.get() == epoch && s.review_id.get() == request)
            else {
                return;
            };
            match result {
                Ok(doc) => s.guard(move |s| {
                    s.clear_browser();
                    s.file.take();
                    s.prepare(&doc.summary(), false);
                    s.heading.set_text("CHANGES");
                    s.toolbar.set_visible(false);
                    s.scroll.set_visible(false);
                    s.status_row.set_visible(false);
                    s.review.append(&doc.widget(comments));
                    s.review.set_visible(true);
                }),
                Err(message) => {
                    if let Some(window) = s.window.upgrade() {
                        gtk::AlertDialog::builder()
                            .message("Cannot display changes")
                            .detail(message)
                            .build()
                            .show(Some(&window));
                    }
                }
            }
        });
    }
}

impl State {
    fn hide(&self) {
        self.search.close();
        self.clear_browser();
        self.review_id.set(self.review_id.get().wrapping_add(1));
        self.root.set_visible(false);
    }

    fn clear_browser(&self) {
        self.workspace_id
            .set(self.workspace_id.get().wrapping_add(1));
        if let Some(browser) = self.browser.take() {
            self.search.close();
            self.pdf.clear();
            self.shelf.remove(&browser.widget);
            self.shelf.set_visible(false);
            self.root.set_visible(false);
            self.file.take();
            self.epoch.set(self.epoch.get().wrapping_add(1));
        }
    }
    fn folder(&self) {
        self.file.take();
        self.prepare("Workspace", false);
        self.heading.set_text("FILES");
        self.toolbar.set_visible(false);
        self.scroll.set_visible(false);
        self.status_row.set_visible(false);
    }
    fn status(&self, text: &str) {
        self.info.set_text(text);
        self.info.set_tooltip_text(Some(text));
    }
    fn dirty(&self) -> bool {
        self.editor.is_editable() && self.editor.buffer().is_modified()
    }
    fn guard(self: &Pane, op: impl FnOnce(&Pane) + 'static) {
        if self.prompting.get() || self.saving.get() {
            return;
        }
        op(self);
    }
    fn update_actions(&self) {
        let b = self.editor.buffer();
        self.canvases.sync(&b);
        self.undo.set_sensitive(b.can_undo());
        self.redo.set_sensitive(b.can_redo());
        if self.editor.is_editable() {
            self.status(if b.is_modified() {
                "Unsaved edits"
            } else {
                "Canvas · Ctrl S to save a copy"
            });
        }
    }
    fn prepare(&self, name: &str, canvas: bool) -> u64 {
        self.search.close();
        self.remember_canvas(!canvas);
        self.sheet.clear();
        self.office.clear();
        self.copy.set_tooltip_text(Some("Copy text"));
        self.markdown.button.set_visible(canvas);
        let generation = self.epoch.get() + 1;
        self.epoch.set(generation);
        if let Some(review) = self.review.first_child() {
            self.review.remove(&review);
        }
        self.review.set_visible(false);
        self.toolbar.set_visible(true);
        self.scroll.set_visible(true);
        self.status_row.set_visible(true);
        self.root.set_visible(true);
        self.heading
            .set_text(if canvas { "CANVAS" } else { "PREVIEW" });
        self.name.set_text(name);
        self.name.set_tooltip_text(Some(name));
        self.pdf.clear();
        for b in [&self.edit, &self.copy] {
            b.set_visible(false);
        }
        self.external.set_visible(!canvas);
        self.files
            .set_visible(!canvas && self.file.borrow().is_some());
        for b in [&self.undo, &self.redo, &self.save] {
            b.set_visible(canvas);
        }
        self.editor.set_editable(canvas);
        // A visible caret enables keyboard selection even on read-only
        // sources. Editing itself remains limited to Canvas buffers.
        self.editor.set_cursor_visible(true);
        self.scroll.set_child(Some(&self.editor));
        if !canvas {
            self.set_text("");
            self.canvases.sync(&self.editor.buffer());
        }
        self.status("Loading…");
        generation
    }
    fn set_text(&self, text: &str) {
        let b = self.editor.buffer();
        b.begin_irreversible_action();
        b.set_text(text);
        b.end_irreversible_action();
        b.place_cursor(&b.start_iter());
        b.set_modified(false);
        self.scroll.vadjustment().set_value(0.0);
    }
    fn render(self: &Pane, turn_page: Option<u32>, line: usize) {
        let Some(path) = self.file.borrow().clone() else {
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let page = turn_page.unwrap_or(1);
        let epoch = if turn_page.is_some() {
            if !self.pdf.request(page) {
                return;
            }
            self.status(&format!("Loading page {page}…"));
            self.epoch.set(self.epoch.get().wrapping_add(1));
            self.epoch.get()
        } else {
            let epoch = self.prepare(&name, false);
            self.editor.grab_focus();
            epoch
        };
        let selection = self.browser.borrow().as_ref().and_then(|b| b.selection());
        let scoped = selection.is_some();
        self.external.set_visible(!scoped);
        self.name.set_tooltip_text(Some(&path.to_string_lossy()));
        self.load_page(epoch, turn_page, line, scoped, move || {
            load(&path, page, selection)
        });
    }
    fn load_page(
        self: &Pane,
        epoch: u64,
        turn_page: Option<u32>,
        line: usize,
        scoped: bool,
        worker: impl FnOnce() -> Result<Page, String> + Send + 'static,
    ) {
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(worker)
                .await
                .unwrap_or_else(|_| Err("Preview worker stopped.".into()));
            let Some(s) = weak.upgrade().filter(|s| s.epoch.get() == epoch) else {
                return;
            };
            if turn_page.is_some() {
                s.pdf.pages.set_sensitive(true);
            }
            match result {
                Err(e) => s.status(&e),
                Ok(Page::Pdf(data, count, source)) => {
                    if let Err(message) = pdf::show(&s, data, turn_page.unwrap_or(1), count, source)
                    {
                        s.status(message);
                    } else {
                        pdf::rendered(&s);
                    }
                }
                Ok(_) if turn_page.is_some() => s.status("The PDF changed. Reopen the file."),
                Ok(Page::Workbook(book)) => s.install_workbook(book, scoped),
                Ok(Page::Document(doc)) => s.install_document(doc, scoped, line),
                Ok(Page::Text(text, meta, table)) => {
                    s.set_text(&text);
                    if line == 0 {
                        s.status(&meta);
                    } else if s.search.jump(line) {
                        s.status(&format!("Line {line} · {meta}"));
                    } else {
                        s.status(&format!("Line {line} unavailable · {meta}"));
                    }
                    s.copy.set_visible(true);
                    s.edit.set_visible(!scoped);
                    s.markdown
                        .button
                        .set_visible(markdown::filename(&s.name.text()));
                    if let Some(result) = table {
                        s.install_sheet(result, line);
                    }
                }
                Ok(Page::Image(data, source)) => {
                    if let Err(message) = pdf::show_image(&s, data, source) {
                        s.status(message);
                    }
                }
            }
        });
    }
    fn save_as(self: &Pane) {
        if self.prompting.get() || !self.editor.is_editable() || self.saving.replace(true) {
            return;
        }
        let s = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title("Save canvas as")
                .initial_name(s.name.text())
                .build();
            match dialog.save_future(s.window.upgrade().as_ref()).await {
                Ok(target) if target.path().is_some() => {
                    let data = ui::content(&s.editor).into_bytes();
                    let flags =
                        gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION;
                    match target
                        .replace_contents_future(data, None, false, flags)
                        .await
                    {
                        Ok((bytes, _)) => {
                            let changed = ui::content(&s.editor).as_bytes() != bytes;
                            s.saved_canvas(
                                target.basename().as_deref(),
                                String::from_utf8(bytes).expect("Canvas text is UTF-8"),
                            );
                            s.editor.buffer().set_modified(changed);
                            s.status(if s.dirty() {
                                "Earlier version saved · unsaved edits"
                            } else {
                                "Saved"
                            });
                        }
                        Err((_, e)) => s.status(&e.to_string()),
                    }
                }
                Ok(_) => s.status("Choose a local file."),
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled) => {}
                Err(e) => s.status(&e.to_string()),
            }
            s.saving.set(false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn office_document_is_plain_text() {
        let xml=br#"<root><text:h>Title</text:h><text:p>One &amp; <text:span>two</text:span><text:tab/>&#x142;</text:p><w:p><w:r><w:t>Word</w:t></w:r></w:p></root>"#;
        assert_eq!(office_text(xml).unwrap(), "Title\nOne & two\tł\nWord\n");
        assert!(office_text(b"<!DOCTYPE doc><text:p>no</text:p>").is_err());
    }
    #[test]
    fn canvas_name_is_a_basename() {
        assert_eq!(file_name("Rust"), "canvas.rs");
        assert_eq!(file_name("../../../tmp/target"), "canvas.txt");
    }
    #[test]
    fn bounded_reads_fail_closed() {
        assert!(bounded(&b"1234"[..], 3).is_err());
        assert_eq!(bounded(&b"1234"[..], 4).unwrap(), b"1234");
    }
}
