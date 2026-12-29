//! An index of actual file cards in this transcript. Never scan a directory,
//! parse raw model output a second time or fetch web content.
#[path = "artifacts/batch.rs"]
mod batch;
#[path = "artifacts/copies.rs"]
mod copies;
use super::{Event, Kind, Sender, emit, image_format, kind};
use crate::{
    explorer, icons,
    press::{self, Style},
    ui::label,
};
use copies::save_new;
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

const MAX_FILES: usize = 1024;
const MAX_IMAGES: usize = 40 * 1024 * 1024;
const PAGE: usize = 50;
type Key = (u64, Reverse<u64>);

#[derive(Clone)]
enum Source {
    Local(PathBuf),
    Embedded(Arc<[u8]>),
}
#[derive(Clone)]
struct Entry {
    source: Source,
    name: String,
    caption: String,
    mine: bool,
}
impl Entry {
    fn bytes(&self) -> usize {
        match &self.source {
            Source::Embedded(data) => data.len(),
            Source::Local(_) => 0,
        }
    }
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.name.to_lowercase().contains(query)
            || self.caption.to_lowercase().contains(query)
            || matches!(&self.source, Source::Local(path) if path.to_string_lossy().to_lowercase().contains(query))
    }
}
#[derive(Default)]
struct Index {
    items: BTreeMap<Key, Entry>,
    posters: BTreeMap<Key, String>,
    stamp: std::cell::OnceCell<String>,
    images: usize,
    sequence: u64,
    pages: u64,
    limited: bool,
    dialog: glib::WeakRef<gtk::Window>,
}
impl Drop for Index {
    fn drop(&mut self) {
        if let Some(window) = self.dialog.upgrade() {
            window.close();
        }
    }
}
impl Index {
    fn file_id(&self, key: Key) -> String {
        let stamp = self
            .stamp
            .get_or_init(|| glib::uuid_string_random().to_string());
        format!("{stamp}-{}-{}", key.0, key.1.0)
    }
    fn insert(&mut self, key: Key, entry: Entry) {
        self.posters.remove(&key);
        if let Source::Local(path) = &entry.source
            && let Some((&previous, _)) = self
                .items
                .iter()
                .find(|(_, e)| matches!(&e.source,Source::Local(p) if p==path))
        {
            if previous < key {
                return;
            }
            self.items.remove(&previous);
        }
        self.images += entry.bytes();
        if let Some(old) = self.items.insert(key, entry) {
            self.images -= old.bytes();
        }
        while self.images > MAX_IMAGES {
            let Some((&key, _)) = self.items.iter().rev().find(|(_, e)| e.bytes() > 0) else {
                break;
            };
            self.images -= self.items.remove(&key).unwrap().bytes();
            self.posters.remove(&key);
            self.limited = true;
        }
        if self.items.len() > MAX_FILES {
            let (last, item) = self.items.pop_last().unwrap();
            self.images -= item.bytes();
            self.posters.remove(&last);
            self.limited = true;
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Files {
    index: Rc<RefCell<Index>>,
    page: u64,
}
#[derive(Clone)]
pub(super) struct Slot {
    index: Weak<RefCell<Index>>,
    key: Key,
    mine: bool,
}
fn safe(s: &str) -> bool {
    !s.chars().any(|c|c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
impl Slot {
    // Resolve bytes only on click. Retaining them on every thumbnail would
    // defeat the transcript's 40 MiB eviction policy.
    pub fn embedded(&self) -> Option<Event> {
        let index = self.index.upgrade()?;
        let index = index.borrow();
        let entry = index.items.get(&self.key)?;
        match &entry.source {
            Source::Embedded(data) => Some(Event::PreviewImage(entry.name.clone(), data.clone())),
            Source::Local(_) => None,
        }
    }
    pub fn poster(&self, encoded: String) {
        if let Some(index) = self.index.upgrade() {
            let mut index = index.borrow_mut();
            if index
                .items
                .get(&self.key)
                .is_some_and(|e| !e.mine && matches!(e.source, Source::Embedded(_)))
            {
                index.posters.insert(self.key, encoded);
                if index.posters.len() > 8 {
                    index.posters.pop_last();
                }
            }
        }
    }
    pub fn path(&self, path: &Path, caption: &str) {
        let Some(index) = self.index.upgrade() else {
            return;
        };
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            return;
        };
        if !path.is_absolute() || path.as_os_str().len() > 4096 || !safe(&path.to_string_lossy()) {
            return;
        }
        let caption = if caption != name && safe(caption) {
            caption.chars().take(150).collect()
        } else {
            String::new()
        };
        index.borrow_mut().insert(
            self.key,
            Entry {
                mine: self.mine,
                source: Source::Local(path.to_owned()),
                name: name.to_string(),
                caption,
            },
        );
    }
    // A worker can finish after a conversation was reset or after an older
    // history page arrived. Preserve the position assigned before decoding.
    pub fn image(&self, data: Vec<u8>) {
        let (Some(index), Some(ext)) = (self.index.upgrade(), image_format(&data)) else {
            return;
        };
        let name = format!(
            "{}-{}.{}",
            if self.mine { "attachment" } else { "image" },
            self.key.1.0,
            ext
        );
        index.borrow_mut().insert(
            self.key,
            Entry {
                mine: self.mine,
                source: Source::Embedded(data.into()),
                name,
                caption: String::new(),
            },
        );
    }
}

impl Files {
    // Serve only the already indexed cards. Never accept a file path from a
    // request, or follow a model link outside the project on a download.
    fn shareable(entry: &Entry, cwd: Option<&Path>) -> bool {
        match &entry.source {
            Source::Embedded(_) => true,
            Source::Local(path) => {
                entry.mine
                    || cwd.is_some_and(|root| {
                        root.is_absolute()
                            && root.parent().is_some()
                            && path.starts_with(root)
                            && path.components().all(|c| {
                                matches!(
                                    c,
                                    std::path::Component::RootDir | std::path::Component::Normal(_)
                                )
                            })
                    })
            }
        }
    }
    pub fn phone_files(&self, cwd: Option<&Path>, seen: &serde_json::Value) -> serde_json::Value {
        let index = self.index.borrow();
        let mut posters = 0;
        let entries = index
            .items
            .iter()
            .filter(|(_, e)| Self::shareable(e, cwd))
            .take(40)
            .map(|(&key, e)| {
                let id = index.file_id(key);
                let mut row =
                    serde_json::json!({"id":id,"name":e.name,"caption":e.caption,"user":e.mine});
                if posters < 4
                    && let Some(data) = index.posters.get(&key)
                    && let Some(cache) = seen.as_array()
                {
                    posters += 1;
                    row["inline"] = true.into();
                    if !cache.iter().take(8).any(|s| s.as_str() == Some(&id)) {
                        row["poster"] = data.as_str().into();
                    }
                }
                row
            })
            .collect();
        serde_json::Value::Array(entries)
    }
    pub fn phone_download(&self, cwd: Option<&Path>, id: &str) -> Option<(String, Vec<u8>)> {
        use std::io::Read;
        const MAX: usize = 6 * 1024 * 1024;
        let index = self.index.borrow();
        let (_, entry) = index
            .items
            .iter()
            .find(|(key, _)| id == index.file_id(**key))?;
        if !Self::shareable(entry, cwd) {
            return None;
        }
        let data = match &entry.source {
            Source::Embedded(data) if data.len() <= MAX => data.to_vec(),
            Source::Embedded(_) => return None,
            Source::Local(path) => {
                let (_, file) = explorer::Selection::for_path(path).ok()?.open().ok()?;
                if file.metadata().ok()?.len() > MAX as u64 {
                    return None;
                }
                let mut data = vec![];
                file.take((MAX + 1) as u64).read_to_end(&mut data).ok()?;
                if data.len() > MAX {
                    return None;
                }
                data
            }
        };
        Some((entry.name.clone(), data))
    }
    pub fn older(&self) -> Self {
        let mut state = self.index.borrow_mut();
        state.pages += 1;
        Self {
            index: self.index.clone(),
            page: state.pages,
        }
    }
    pub fn slot(&self, mine: bool) -> Slot {
        let mut state = self.index.borrow_mut();
        state.sequence += 1;
        Slot {
            index: Rc::downgrade(&self.index),
            key: (self.page, Reverse(state.sequence)),
            mine,
        }
    }
    pub fn show(&self, parent: &gtk::ApplicationWindow, tx: Option<&Sender>, cwd: Option<&Path>) {
        let mut index = self.index.borrow_mut();
        if let Some(dialog) = index.dialog.upgrade() {
            dialog.present();
            return;
        }
        let window = gtk::Window::builder()
            .title("Chat files")
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .default_width(620)
            .default_height(475)
            .build();
        index.dialog = window.downgrade();
        let body = gtk::Box::new(V, 10);
        body.add_css_class("chat-files");
        let head = gtk::Box::new(H, 8);
        let title = label("FILES   /   THIS CHAT", "section");
        title.set_hexpand(true);
        head.append(&title);
        let count = label("", "minor");
        let prev = icons::button("go-previous-symbolic");
        prev.set_tooltip_text(Some("Previous 50 files"));
        let next = icons::button("go-next-symbolic");
        next.set_tooltip_text(Some("Next 50 files"));
        head.append(&prev);
        head.append(&count);
        head.append(&next);
        body.append(&head);
        let tools = gtk::Box::new(H, 10);
        let query = gtk::Entry::builder()
            .placeholder_text("Find a file…")
            .hexpand(true)
            .max_length(256)
            .build();
        let field = press::plate(&query, &query, Style::Field);
        field.set_hexpand(true);
        tools.append(&field);
        let filters = gtk::DropDown::from_strings(&[
            "All files",
            "From replies",
            "From you",
            "Images",
            "Audio & video",
        ]);
        tools.append(&filters);
        body.append(&tools);
        let rows = gtk::Box::new(V, 0);
        rows.add_css_class("file-rows");
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        let pane = press::plate(&scroll, &rows, Style::Panel);
        pane.set_vexpand(true);
        body.append(&pane);
        let snapshot: Rc<Vec<_>> = Rc::new(index.items.values().cloned().collect());
        let bottom = gtk::Box::new(H, 8);
        let status = label(
            if index.limited {
                "Showing the newest files within the size limits."
            } else {
                "From loaded messages  ·  Local files show current contents."
            },
            "minor",
        );
        status.set_wrap(true);
        status.set_hexpand(true);
        status.set_max_width_chars(42);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.set_lines(2);
        let batch = batch::Batch::mount(&window, &body, snapshot.clone(), &status);
        bottom.append(&status);
        let close = gtk::Button::new();
        press::key(&close, &label("CLOSE", "action"), Style::Key);
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        bottom.append(&close);
        body.append(&bottom);
        window.set_child(Some(&body));
        escape(&window);
        drop(index);
        let weak = window.downgrade();
        let displayed = rows.downgrade();
        query.connect_activate(move |_| {
            if let Some(first) = displayed
                .upgrade()
                .and_then(|b| b.first_child())
                .and_then(|b| b.first_child())
                .and_then(|b| b.next_sibling())
                .and_downcast::<gtk::Button>()
            {
                first.emit_clicked();
            }
        });
        let tx = tx.cloned();
        let base = cwd.map(Path::to_owned);
        let buttons = (prev.downgrade(), next.downgrade());
        let offset = Rc::new(std::cell::Cell::new(0usize));
        let cursor = offset.clone();
        let refresh = Rc::new(move |query: &str, filter: u32, start: usize| {
            let Some(parent) = weak.upgrade() else { return };
            while let Some(row) = rows.first_child() {
                rows.remove(&row)
            }
            let query = query.trim().to_lowercase();
            let matches: Vec<_> = snapshot
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.matches(&query)
                        && match filter {
                            1 => !e.mine,
                            2 => e.mine,
                            3 => kind(Path::new(&e.name)) == Kind::Image,
                            4 => matches!(kind(Path::new(&e.name)), Kind::Audio | Kind::Video),
                            _ => true,
                        }
                })
                .collect();
            let n = matches.len();
            let start = start.min(n.saturating_sub(1) / PAGE * PAGE);
            cursor.set(start);
            if let (Some(a), Some(b)) = (buttons.0.upgrade(), buttons.1.upgrade()) {
                a.set_visible(n > PAGE);
                b.set_visible(n > PAGE);
                a.set_sensitive(start != 0);
                b.set_sensitive(start + PAGE < n);
            }
            if n > PAGE {
                count.set_text(&format!("{}–{} / {}", start + 1, (start + PAGE).min(n), n));
            } else {
                count.set_text(&format!("{} / {}", n, snapshot.len()));
            }
            batch.filter(matches.iter().map(|(i, _)| *i).collect());
            for (i, e) in matches.into_iter().skip(start).take(PAGE) {
                let item = row(e, base.as_deref(), &parent, tx.as_ref(), &status);
                item.prepend(&batch.check(i, &e.name));
                rows.append(&item);
            }
            if n == 0 {
                let message = label(
                    if snapshot.is_empty() {
                        "No files in the loaded messages."
                    } else {
                        "No files match this search."
                    },
                    "minor",
                );
                message.set_margin_start(10);
                message.set_margin_top(15);
                rows.append(&message);
            }
            scroll.vadjustment().set_value(0.);
        });
        refresh("", 0, 0);
        for (button, forward) in [(prev, false), (next, true)] {
            let (f, q) = (filters.downgrade(), query.downgrade());
            let update = refresh.clone();
            let offset = offset.clone();
            button.connect_clicked(move |_| {
                if let (Some(f), Some(q)) = (f.upgrade(), q.upgrade()) {
                    let start = offset.get();
                    update(
                        &q.text(),
                        f.selected(),
                        if forward {
                            start + PAGE
                        } else {
                            start.saturating_sub(PAGE)
                        },
                    );
                }
            });
        }
        let f = filters.downgrade();
        let update = refresh.clone();
        query.connect_changed(move |q| {
            if let Some(f) = f.upgrade() {
                update(&q.text(), f.selected(), 0)
            }
        });
        let q = query.downgrade();
        filters.connect_selected_notify(move |f| {
            if let Some(q) = q.upgrade() {
                refresh(&q.text(), f.selected(), 0)
            }
        });
        query.grab_focus();
        window.present();
    }
}

pub(super) fn escape(w: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let weak = w.downgrade();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(window) = weak.upgrade()
        {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);
}

fn row(
    e: &Entry,
    cwd: Option<&Path>,
    parent: &gtk::Window,
    tx: Option<&Sender>,
    status: &gtk::Label,
) -> gtk::Box {
    let line = gtk::Box::new(H, 6);
    line.add_css_class("file-row");
    let open = gtk::Button::new();
    open.set_hexpand(true);
    let summary = gtk::Box::new(H, 12);
    let icon = match kind(Path::new(&e.name)) {
        Kind::Image => "image-x-generic-symbolic",
        Kind::Video => "video-x-generic-symbolic",
        Kind::Audio => "audio-x-generic-symbolic",
        Kind::File => "text-x-generic-symbolic",
    };
    summary.append(&icons::icon(icon));
    let titles = gtk::Box::new(V, 3);
    let name = crate::ui::short(&e.name);
    name.add_css_class("title");
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    titles.append(&name);
    let who = if e.mine { "YOU" } else { "CODEX" };
    let detail = match &e.source {
        Source::Local(p) => {
            let shown = cwd.and_then(|base| p.strip_prefix(base).ok()).unwrap_or(p);
            let folder = shown.parent().filter(|x| !x.as_os_str().is_empty());
            match (e.caption.as_str(), folder) {
                ("", None) => "Local file".into(),
                ("", Some(p)) => p.to_string_lossy().to_string(),
                (text, None) => text.to_owned(),
                (text, Some(p)) => format!("{text}  ·  {}", p.to_string_lossy()),
            }
        }
        Source::Embedded(data) => format!("Embedded image  ·  {} KiB", data.len().div_ceil(1024)),
    };
    let subtitle = crate::ui::short(&format!("{who}  /  {detail}"));
    subtitle.add_css_class("minor");
    titles.append(&subtitle);
    summary.append(&titles);
    open.set_child(Some(&summary));
    line.append(&open);
    let weak = parent.downgrade();
    match &e.source {
        Source::Local(path) => {
            let copy = icons::button("edit-copy-symbolic");
            copy.set_tooltip_text(Some("Copy full path"));
            let p = path.clone();
            let note = status.clone();
            copy.connect_clicked(move |b| {
                b.clipboard().set_text(&p.to_string_lossy());
                note.set_text("Path copied");
            });
            line.append(&copy);
            open.set_tooltip_text(Some(&format!("Preview  ·  {}", path.to_string_lossy())));
            if let Some(tx) = tx {
                let tx = tx.clone();
                let p = path.clone();
                open.connect_clicked(move |_| {
                    if let Some(parent) = weak.upgrade() {
                        if matches!(kind(&p), Kind::Audio | Kind::Video) {
                            super::playback_window(&parent, &p);
                        } else {
                            parent.close();
                            emit(&tx, Event::Preview(p.clone()));
                        }
                    }
                });
            }
        }
        Source::Embedded(data) => {
            let data = data.clone();
            let title = e.name.clone();
            open.set_tooltip_text(Some("Preview embedded image"));
            if let Some(tx) = tx {
                let tx = tx.clone();
                open.connect_clicked(move |_| {
                    if let Some(parent) = weak.upgrade() {
                        parent.close();
                        emit(&tx, Event::PreviewImage(title.clone(), data.clone()));
                    }
                });
            } else {
                open.set_sensitive(false);
            }
        }
    }
    let save = gtk::Button::new();
    press::key(&save, &label("SAVE AS", "action"), Style::Key);
    let entry = e.clone();
    let note = status.clone();
    let weak = parent.downgrade();
    save.connect_clicked(move |button| {
        let Some(window) = weak.upgrade() else { return };
        let entry = entry.clone();
        let status = note.clone();
        let button = button.clone();
        button.set_sensitive(false);
        glib::MainContext::default().spawn_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title("Save a new copy")
                .initial_name(&entry.name)
                .build();
            match dialog.save_future(Some(&window)).await {
                Ok(target) => {
                    status.set_text("Saving…");
                    let path = target.path();
                    let result = gio::spawn_blocking(move || {
                        let dest = path.ok_or("Choose a local file.")?;
                        save_new(&entry.source, &dest)
                    })
                    .await;
                    match result {
                        Ok(Ok(())) => status.set_text("Copy saved"),
                        Ok(Err(err)) => status.set_text(&err.replace('\0', "�")),
                        Err(_) => status.set_text("Could not save this file."),
                    }
                }
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled) => {}
                Err(e) => status.set_text(&e.to_string()),
            }
            button.set_sensitive(true);
        });
    });
    line.append(&save);
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loaded_pages_and_async_images_keep_chat_order() {
        let files = Files::default();
        files.slot(true).path(Path::new("/notes.md"), "");
        let image = files.slot(false);
        files.slot(false).path(Path::new("/final.pdf"), "Manual");
        let older = files.older();
        older.slot(true).path(Path::new("/old.md"), "");
        older.slot(true).path(Path::new("/final.pdf"), "Earlier");
        image.image(b"GIF89atest".to_vec());
        let index = files.index.borrow();
        let names: Vec<_> = index.items.values().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["final.pdf", "image-2.gif", "notes.md", "old.md"]);
        let first = index.items.first_key_value().unwrap().1;
        assert!(first.matches("manual"));
        assert!(!first.mine);
    }
    #[test]
    fn phone_file_ids_expire_with_the_index_and_do_not_disclose_paths() {
        let files = Files::default();
        files.slot(true).path(Path::new("/uploads/sample.txt"), "");
        files
            .slot(false)
            .path(Path::new("/project/sample.txt"), "Result");
        files
            .slot(false)
            .path(Path::new("/outside/hidden.jpg"), "Secret");
        let list = files.phone_files(Some(Path::new("/project")), &serde_json::Value::Null);
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["caption"], "Result");
        assert_eq!(list[0]["user"], false);
        assert_eq!(list[1]["user"], true);
        assert_ne!(list[0]["id"], list[1]["id"]);
        assert!(!list.to_string().contains('/'));
        let img = Files::default();
        img.slot(false).image(b"GIF89atest".to_vec());
        assert!(
            img.phone_download(None, list[1]["id"].as_str().unwrap())
                .is_none()
        );
    }
    #[test]
    fn phone_posters_are_opt_in_bounded_and_cached() {
        let files = Files::default();
        for _ in 0..10 {
            let s = files.slot(false);
            s.image(b"GIF89atest".to_vec());
            s.poster("jpeg".into());
        }
        let private = files.slot(true);
        private.image(b"GIF89atest".to_vec());
        private.poster("invalid".into());
        assert_eq!(files.index.borrow().posters.len(), 8);
        let base = files.phone_files(None, &serde_json::Value::Null);
        assert!(!base.to_string().contains("poster"));
        let first = files.phone_files(None, &serde_json::json!([]));
        assert!(first[0]["poster"].is_null());
        let shown: Vec<_> = first
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["poster"] == "jpeg")
            .map(|v| v["id"].clone())
            .collect();
        assert_eq!(shown.len(), 4);
        let next = files.phone_files(None, &shown.into());
        assert!(!next.to_string().contains("poster"));
        assert_eq!(next[1]["inline"], true);
    }
    #[test]
    fn stale_images_and_deceptive_names_are_excluded() {
        let files = Files::default();
        let stale = files.slot(false);
        drop(files);
        let files = Files::default();
        stale.image(b"GIF89a".to_vec());
        files.slot(false).path(Path::new("x.png"), "");
        files.slot(false).path(Path::new("/x\u{202e}exe.png"), "");
        files.slot(false).image(b"https://example.org".to_vec());
        assert!(files.index.borrow().items.is_empty());
    }
    #[test]
    fn write_private_copy_preserves_original_and_rejects_special_sources() {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        let base = std::env::temp_dir().join(format!(
            "chat-copy-{}-{}",
            std::process::id(),
            glib::monotonic_time()
        ));
        fs::create_dir(&base).unwrap();
        let dest = base.join("copy.gif");
        let src = base.join("original.gif");
        let bytes = b"GIF89adata";
        save_new(&Source::Embedded(bytes.as_slice().into()), &src).unwrap();
        save_new(&Source::Local(src.clone()), &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), bytes);
        assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o077, 0);
        assert!(save_new(&Source::Embedded(b"x".as_slice().into()), &dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), bytes);
        let link = base.join("link");
        symlink(&src, &link).unwrap();
        for path in [link, PathBuf::from("/dev/null"), base.clone()] {
            assert!(save_new(&Source::Local(path), &base.join("no")).is_err());
        }
        assert!(!base.join("no").exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
