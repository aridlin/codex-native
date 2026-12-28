//! Workspace browser. All traversal is relative to pinned directory
//! descriptors. Only explicit Text searches read file contents.
mod contents;
mod patterns;
mod picks;
mod tree;
use crate::{Event, Sender, emit, icons, ui};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gio, glib,
    prelude::*,
};
use patterns::Patterns;
use std::{
    cell::{Cell, RefCell},
    fs::{self, File, OpenOptions},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

const LIMIT: usize = 10_000;
const INVALID: &str = "Choose a regular file inside this workspace.";
const CHANGED: &str = "Workspace folder changed. Reopen Files to refresh.";

pub struct Request {
    pub files: Vec<Selection>,
    pub reply: futures_channel::oneshot::Sender<Result<usize, String>>,
}
// Linux O_PATH and O_NOFOLLOW. The handle can be inspected before any read,
// so a special file (including a FIFO) cannot block the worker.
const PATH_ONLY: i32 = 0o10000000;
const NO_FOLLOW: i32 = 0o400000;

fn fd(handle: &File) -> PathBuf {
    format!("/proc/self/fd/{}", handle.as_raw_fd()).into()
}
fn pin(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .custom_flags(PATH_ONLY | NO_FOLLOW)
        .open(path)
        .map_err(|e| e.to_string())
}
fn walk(base: &File, relative: &Path) -> Result<File, String> {
    let mut entry = base.try_clone().map_err(|e| e.to_string())?;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(INVALID.into());
        };
        entry = pin(&fd(&entry).join(name))?;
        let kind = entry.metadata().map_err(|e| e.to_string())?.file_type();
        if !kind.is_dir() && !kind.is_file() {
            return Err(INVALID.into());
        }
    }
    Ok(entry)
}
fn root_handle(path: &Path) -> Result<File, String> {
    let relative = path.strip_prefix("/").map_err(|_| INVALID)?;
    let handle = walk(&pin(Path::new("/"))?, relative)?;
    if !handle.metadata().is_ok_and(|m| m.is_dir()) {
        return Err(CHANGED.into());
    }
    Ok(handle)
}

#[derive(Debug)]
struct Root {
    path: PathBuf,
    handle: File,
}
impl Root {
    fn new(path: PathBuf) -> Result<Arc<Self>, String> {
        let handle = root_handle(&path)?;
        Ok(Arc::new(Self { path, handle }))
    }
    fn entry(&self, relative: &Path) -> Result<File, String> {
        let new = root_handle(&self.path)?.metadata().map_err(|_| CHANGED)?;
        let original = self.handle.metadata().map_err(|_| CHANGED)?;
        if (new.dev(), new.ino()) != (original.dev(), original.ino()) {
            return Err(CHANGED.into());
        }
        walk(&self.handle, relative)
    }
}

/// A file selected by a specific browser instance. Both preview and the
/// attachment worker must read this descriptor, not reopen the display path.
#[derive(Clone, Debug)]
pub struct Selection {
    root: Arc<Root>,
    relative: PathBuf,
    location: Option<(usize, contents::Version)>,
}
impl Selection {
    /// Pin the existing parent of a single absolute file. Like a browser
    /// selection, this rejects symlinks in every component and special files.
    pub(crate) fn for_path(path: &Path) -> Result<Self, String> {
        let parent = path.parent().ok_or(INVALID)?;
        Ok(Self {
            root: Root::new(parent.to_owned())?,
            relative: path.file_name().ok_or(INVALID)?.into(),
            location: None,
        })
    }

    pub fn path(&self) -> PathBuf {
        self.root.path.join(&self.relative)
    }
    pub fn line(&self) -> usize {
        self.location.map_or(0, |(line, _)| line)
    }
    pub fn open(self) -> Result<(PathBuf, File), String> {
        let leaf = self.root.entry(&self.relative)?;
        let meta = leaf.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err(INVALID.into());
        }
        if let Some((line, version)) = self.location
            && contents::Version::from(&meta) != version
        {
            return Err(if line == 0 {
                "File changed · select again"
            } else {
                "File changed · refresh and reselect"
            }
            .into());
        }
        let input = File::open(fd(&leaf)).map_err(|e| e.to_string())?;
        Ok((self.path(), input))
    }
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    lower: String,
    folder: bool,
    hit: Option<Box<contents::Hit>>,
}
impl Entry {
    fn icon(&self) -> &'static str {
        if self.folder {
            return "folder-symbolic";
        }
        match self
            .lower
            .rsplit_once('.')
            .map(|(_, x)| x)
            .unwrap_or_default()
        {
            "jpg" | "jpeg" | "gif" | "webp" | "png" | "bmp" | "svg" => "image-x-generic-symbolic",
            "mp3" | "ogg" | "flac" | "wav" | "m4a" => "audio-x-generic-symbolic",
            "mp4" | "mkv" | "webm" => "video-x-generic-symbolic",
            _ => "text-x-generic-symbolic",
        }
    }
}
#[derive(Default)]
struct Listing {
    entries: Vec<Entry>,
    skipped: usize,
    limited: bool,
}
enum Source {
    Folder(Listing),
    Tree(Arc<tree::Index>),
    Text(Vec<Entry>, String),
}
fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}
fn inspect(entry: fs::DirEntry) -> Option<(String, bool)> {
    let name = entry.file_name().into_string().ok()?;
    let kind = entry.file_type().ok()?;
    if (!kind.is_file() && !kind.is_dir()) || name.chars().any(unsafe_char) {
        return None;
    }
    Some((name, kind.is_dir()))
}
fn list(root: &Root, dir: &Path) -> Result<Listing, String> {
    let handle = root.entry(dir)?;
    let stream = fs::read_dir(fd(&handle)).map_err(|e| e.to_string())?;
    let mut page = Listing::default();
    for (index, entry) in stream.enumerate() {
        if index == LIMIT {
            page.limited = true;
            break;
        }
        let Some((name, folder)) = entry.ok().and_then(inspect) else {
            page.skipped += 1;
            continue;
        };
        page.entries.push(Entry {
            lower: name.to_lowercase(),
            name,
            folder,
            hit: None,
        });
    }
    page.entries.sort_unstable_by(|a, b| {
        b.folder
            .cmp(&a.folder)
            .then_with(|| a.lower.cmp(&b.lower))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(page)
}
fn icon(name: &str, tip: &str) -> gtk::Button {
    let b = icons::button(name);
    b.set_tooltip_text(Some(tip));
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}
#[derive(Default)]
struct Criteria {
    needle: String,
    hidden: bool,
}
impl Criteria {
    fn shows(&self, entry: &Entry) -> bool {
        (self.hidden || !entry.name.starts_with('.')) && entry.lower.contains(&self.needle)
    }
}

pub struct Browser {
    pub widget: gtk::Box,
    folder: gtk::Box,
    up: gtk::Button,
    crumb: gtk::Label,
    attach: gtk::Button,
    search: gtk::SearchEntry,
    filter_files: gtk::ToggleButton,
    patterns: gtk::SearchEntry,
    tree: gtk::ToggleButton,
    text: gtk::ToggleButton,
    searching: Cell<bool>,
    hidden: gtk::ToggleButton,
    index: RefCell<Option<Arc<tree::Index>>>,
    scan_token: RefCell<Arc<()>>,
    preview_first: Cell<bool>,
    status: gtk::Label,
    store: gio::ListStore,
    visible: gtk::FilterListModel,
    list: gtk::ListView,
    root: RefCell<Option<Arc<Root>>>,
    base: PathBuf,
    dir: RefCell<PathBuf>,
    selected: RefCell<Option<Selection>>,
    picks: picks::Picks,
    generation: Cell<u64>,
    suffix: RefCell<Option<String>>,
    tx: Sender,
    show: Box<dyn Fn(Option<Selection>)>,
}

impl Browser {
    pub fn new(base: PathBuf, tx: Sender, show: impl Fn(Option<Selection>) + 'static) -> Rc<Self> {
        let widget = gtk::Box::new(V, 6);
        widget.add_css_class("explorer");
        let nav = gtk::Box::new(H, 4);
        nav.add_css_class("folder-nav");
        let up = icon("go-previous-symbolic", "Parent folder");
        nav.append(&up);
        let home = gtk::Button::new();
        home.set_hexpand(true);
        home.set_tooltip_text(Some("Workspace root"));
        let crumb = ui::short("");
        crumb.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        home.set_child(Some(&crumb));
        nav.append(&home);
        let filter_files = gtk::ToggleButton::new();
        filter_files.set_child(Some(&ui::label("Filter", "")));
        filter_files.set_tooltip_text(Some("Filter file names and paths · turn off to clear"));
        filter_files.set_visible(false);
        nav.append(&filter_files);
        let attach = icon("mail-attachment-symbolic", "Attach to this chat");
        attach.set_visible(false);
        nav.append(&attach);
        let copy = icon("edit-copy-symbolic", "Copy full path");
        nav.append(&copy);
        widget.append(&nav);

        let folder = gtk::Box::new(V, 6);
        folder.set_vexpand(true);
        widget.append(&folder);
        let line = gtk::Box::new(H, 4);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Filter this folder"));
        search.set_hexpand(true);
        search.set_width_chars(6);
        line.append(&search);
        let text = gtk::ToggleButton::with_label("Text");
        text.set_tooltip_text(Some(
            "Search file contents in this folder and its subfolders",
        ));
        line.append(&text);
        let tree = gtk::ToggleButton::with_label("Tree");
        tree.set_tooltip_text(Some("Search files in this folder and its subfolders"));
        line.append(&tree);
        let hidden = gtk::ToggleButton::with_label(".*");
        hidden.set_tooltip_text(Some("Show hidden files and folders"));
        line.append(&hidden);
        let refresh = icon("view-refresh-symbolic", "Refresh folder");
        line.append(&refresh);
        folder.append(&line);

        let filter_bar = gtk::Box::new(H, 5);
        filter_bar.set_visible(false);
        filter_bar.append(&ui::label("Files", "minor"));
        let patterns = gtk::SearchEntry::new();
        patterns.set_placeholder_text(Some("*.md, *.txt, !archive/**"));
        patterns.set_hexpand(true);
        patterns.set_width_chars(6);
        patterns.update_property(&[gtk::accessible::Property::Label("File patterns")]);
        filter_bar.append(&patterns);
        let guide = gtk::MenuButton::new();
        guide.set_label("?");
        guide.set_tooltip_text(Some("How to filter files"));
        guide.update_property(&[gtk::accessible::Property::Label("How to filter files")]);
        let help = gtk::Popover::new();
        let examples = gtk::Box::new(V, 6);
        examples.append(&ui::label("FILE PATTERNS", "action"));
        examples.append(&ui::label(
            "Separate patterns with commas.\nUse ! to exclude matches.\nCase is ignored.",
            "",
        ));
        examples.append(&ui::label(
            "*.rs, *.md   Files anywhere\nsrc/*.rs     Directly in src\n./*.md       Current folder only\n!tests/**    Skip the tests tree\n!**/old/**   Skip old at any depth", "minor",
        ));
        examples.append(&ui::label(
            "* matches part of a name\n? matches one character\n** matches any number of folders",
            "",
        ));
        help.set_child(Some(&examples));
        guide.set_popover(Some(&help));
        filter_bar.append(&guide);
        folder.append(&filter_bar);

        let criteria = Rc::new(RefCell::new(Criteria::default()));
        let test = criteria.clone();
        let recursive = tree.clone();
        let content = text.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            recursive.is_active()
                || content.is_active()
                || obj
                    .downcast_ref::<glib::BoxedAnyObject>()
                    .is_some_and(|o| test.borrow().shows(&o.borrow::<Entry>()))
        });
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let visible = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selected = gtk::SingleSelection::new(Some(visible.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selected), Some(factory.clone()));
        list.set_single_click_activate(true);
        list.add_css_class("file-list");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        folder.append(&scroll);
        let status = ui::short("");
        status.add_css_class("minor");
        folder.append(&status);
        let picks = picks::Picks::new(&folder);
        let browser = Rc::new(Self {
            picks,
            widget,
            folder,
            up,
            crumb,
            attach,
            search,
            filter_files,
            patterns,
            tree,
            text,
            searching: Cell::new(false),
            hidden,
            index: RefCell::default(),
            scan_token: RefCell::default(),
            preview_first: Cell::new(false),
            status,
            store,
            visible,
            list,
            root: RefCell::default(),
            base,
            dir: RefCell::default(),
            selected: RefCell::default(),
            generation: Cell::new(0),
            suffix: RefCell::default(),
            tx,
            show: Box::new(show),
        });
        let weak = Rc::downgrade(&browser);
        factory.connect_bind(move |_, obj| {
            let Some(row) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(value) = row.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            if let Some(b) = weak.upgrade() {
                row.set_child(Some(&b.row(&value.borrow::<Entry>())));
            }
        });
        let weak = Rc::downgrade(&browser);
        browser.list.connect_activate(move |_, i| {
            if let Some(b) = weak.upgrade() {
                b.activate(i);
            }
        });
        for field in [&browser.search, &browser.patterns] {
            let weak = Rc::downgrade(&browser);
            field.connect_activate(move |_| {
                if let Some(b) = weak.upgrade() {
                    if (b.tree.is_active() || b.searching.get()) && b.visible.n_items() == 0 {
                        // Enter can precede the worker result for the final key.
                        b.preview_first.set(true);
                    } else {
                        b.activate(0);
                    }
                }
            });
        }
        let weak = Rc::downgrade(&browser);
        browser.up.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.back();
            }
        });
        let weak = Rc::downgrade(&browser);
        home.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                if b.selection().is_some() {
                    b.back();
                }
                b.scan(PathBuf::new(), true);
            }
        });
        let weak = Rc::downgrade(&browser);
        refresh.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.refresh();
            }
        });
        let weak = Rc::downgrade(&browser);
        let bar = filter_bar.clone();
        browser.filter_files.connect_toggled(move |button| {
            let Some(b) = weak.upgrade() else { return };
            bar.set_visible(button.is_active());
            if button.is_active() {
                b.patterns.grab_focus();
            } else {
                b.patterns.set_text("");
                b.focus();
            }
        });
        let weak = Rc::downgrade(&browser);
        browser.patterns.connect_changed(move |_| {
            if let Some(b) = weak.upgrade() {
                b.update_search();
            }
        });
        for mode in [&browser.tree, &browser.text] {
            let weak = Rc::downgrade(&browser);
            let bar = filter_bar.clone();
            mode.connect_toggled(move |button| {
                let Some(b) = weak.upgrade() else { return };
                let other = if button == &b.tree { &b.text } else { &b.tree };
                if button.is_active() {
                    other.set_active(false);
                } else if other.is_active() {
                    return;
                }
                let recursive = b.tree.is_active() || b.text.is_active();
                b.filter_files.set_visible(recursive);
                bar.set_visible(recursive && b.filter_files.is_active());
                b.search.set_placeholder_text(Some(if b.text.is_active() {
                    "Search contents"
                } else if b.tree.is_active() {
                    "File name or path"
                } else {
                    "Filter this folder"
                }));
                b.refresh();
                b.focus();
            });
        }
        let weak = Rc::downgrade(&browser);
        browser.widget.connect_unmap(move |_| {
            if let Some(b) = weak.upgrade()
                && b.searching.replace(false)
            {
                b.scan_token.replace(Arc::new(()));
                b.pending("Search paused · refresh to search again");
            }
        });
        let weak = Rc::downgrade(&browser);
        copy.connect_clicked(move |button| {
            if let Some(b) = weak.upgrade() {
                let path = b
                    .selection()
                    .map_or_else(|| b.base.join(&*b.dir.borrow()), |s| s.path());
                copy_path(button, &path);
            }
        });
        let weak = Rc::downgrade(&browser);
        browser.attach.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade()
                && let Some(s) = b.selection()
            {
                b.submit_one(s);
            }
        });
        let weak = Rc::downgrade(&browser);
        let by_name = criteria.clone();
        let query = filter.clone();
        browser.search.connect_changed(move |entry| {
            by_name.borrow_mut().needle = entry.text().to_lowercase();
            if let Some(b) = weak.upgrade() {
                if b.tree.is_active() || b.text.is_active() {
                    b.update_search();
                } else {
                    query.changed(gtk::FilterChange::Different);
                    b.count();
                }
            }
        });
        let weak = Rc::downgrade(&browser);
        browser.hidden.connect_toggled(move |button| {
            criteria.borrow_mut().hidden = button.is_active();
            if let Some(b) = weak.upgrade() {
                if b.tree.is_active() || b.text.is_active() {
                    b.refresh();
                } else {
                    filter.changed(gtk::FilterChange::Different);
                    b.count();
                }
            }
        });
        browser.bind_picks();
        browser.scan(PathBuf::new(), false);
        browser
    }
    pub fn selection(&self) -> Option<Selection> {
        self.selected.borrow().clone()
    }
    pub fn accepts(&self, choice: &Selection) -> bool {
        self.root
            .borrow()
            .as_ref()
            .is_some_and(|root| Arc::ptr_eq(root, &choice.root))
    }
    pub fn focus(&self) {
        self.search.grab_focus();
    }
    fn update_search(self: &Rc<Self>) {
        if self.text.is_active() {
            self.refresh();
        } else if self.tree.is_active() {
            self.preview_first.set(false);
            self.search_tree();
        }
    }
    fn count(&self) {
        let suffix = self.suffix.borrow();
        let Some(extra) = suffix.as_ref() else { return };
        let n = self.visible.n_items();
        let total = self.store.n_items();
        let text = if total == 0 {
            "Empty folder".to_owned()
        } else if total == 1 && n == 1 {
            "1 item".to_owned()
        } else if total == n {
            format!("{n} items")
        } else {
            format!("{n} of {total} items")
        };
        self.feedback(&format!("{text}{extra}"), false);
    }
    fn refresh(self: &Rc<Self>) {
        let dir = self.dir.borrow().clone();
        self.scan(dir, false);
    }
    fn pending(&self, message: &str) -> u64 {
        let ticket = self.generation.get().wrapping_add(1);
        self.generation.set(ticket);
        self.suffix.take();
        self.store.remove_all();
        self.status.remove_css_class("error");
        self.status.set_text(message);
        self.status.set_tooltip_text(None);
        ticket
    }
    fn populate(&self, entries: Vec<Entry>) {
        let objects: Vec<_> = entries.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.extend_from_slice(&objects);
    }
    fn file_patterns(&self) -> Option<Patterns> {
        Patterns::parse(&self.patterns.text())
            .inspect_err(|message| self.feedback(message, true))
            .ok()
    }
    fn search_tree(self: &Rc<Self>) {
        let Some(index) = self.index.borrow().clone() else {
            return;
        };
        let ticket = self.pending("Filtering files…");
        self.scan_token.replace(Arc::new(()));
        let token = Arc::downgrade(&self.scan_token.borrow());
        let Some(patterns) = self.file_patterns() else {
            return;
        };
        let query = self.search.text().to_lowercase();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(65)).await;
            if weak.upgrade().is_none_or(|b| b.generation.get() != ticket) {
                return;
            }
            let result = gio::spawn_blocking(move || index.search(&query, &patterns, &token)).await;
            let Some(b) = weak.upgrade().filter(|b| b.generation.get() == ticket) else {
                return;
            };
            let Ok((rows, status)) = result else {
                b.status
                    .set_text("Search worker stopped. Refresh to retry.");
                return;
            };
            b.populate(rows);
            b.status.set_text(&status);
            b.status.set_tooltip_text(Some(&tree::tooltip(&status)));
            if b.preview_first.replace(false) {
                b.activate(0);
            }
        });
    }
    fn scan(self: &Rc<Self>, dir: PathBuf, reset: bool) {
        self.index.take();
        self.preview_first.set(false);
        self.scan_token.replace(Arc::new(()));
        let token = Arc::downgrade(&self.scan_token.borrow());
        let tree = self.tree.is_active();
        let hidden = self.hidden.is_active();
        self.searching.set(false);
        self.up.set_sensitive(!dir.as_os_str().is_empty());
        self.dir.replace(dir.clone());
        let root_name = self.base.file_name().unwrap_or_default().to_string_lossy();
        let mut crumb = if root_name.is_empty() {
            "/".into()
        } else {
            root_name.into_owned()
        };
        for part in dir.iter() {
            crumb.push_str(" / ");
            crumb.push_str(&part.to_string_lossy());
        }
        self.crumb.set_text(&crumb);
        self.crumb
            .set_tooltip_text(Some(&format!("Back to workspace root · {crumb}")));
        if reset && !self.search.text().is_empty() {
            self.search.set_text("");
        }
        let text = self.text.is_active();
        let query = self.search.text().to_string();
        let ticket = self.pending(if text {
            "Searching text…"
        } else if tree {
            "Scanning subfolders…"
        } else {
            "Reading folder…"
        });
        let patterns = if text {
            let Some(patterns) = self.file_patterns() else {
                return;
            };
            if let Err(message) = contents::validate(&query) {
                self.status.set_text(message);
                self.status
                    .set_tooltip_text(Some(&contents::tooltip(message)));
                return;
            }
            self.searching.set(true);
            patterns
        } else {
            Patterns::default()
        };
        let pinned = self.root.borrow().clone();
        let base = self.base.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            if text {
                glib::timeout_future(std::time::Duration::from_millis(250)).await;
                if token.strong_count() == 0 {
                    return;
                }
            }
            let result = gio::spawn_blocking(move || -> Result<_, String> {
                let root = match pinned {
                    Some(r) => r,
                    None => Root::new(base)?,
                };
                let listing = if text {
                    let (rows, status) =
                        contents::search(&root, &dir, hidden, &query, &patterns, token)?;
                    Source::Text(rows, status)
                } else if tree {
                    Source::Tree(tree::Index::build(&root, &dir, hidden, token)?)
                } else {
                    Source::Folder(list(&root, &dir)?)
                };
                Ok((root, listing))
            })
            .await
            .unwrap_or_else(|_| Err("Folder worker stopped.".into()));
            let Some(b) = weak.upgrade().filter(|b| b.generation.get() == ticket) else {
                return;
            };
            b.searching.set(false);
            match result {
                Ok((root, Source::Text(rows, status))) => {
                    b.root.replace(Some(root));
                    b.populate(rows);
                    b.status.set_text(&status);
                    b.status.set_tooltip_text(Some(&contents::tooltip(&status)));
                    if b.preview_first.replace(false) {
                        b.activate(0);
                    }
                }
                Ok((root, Source::Tree(index))) => {
                    b.root.replace(Some(root));
                    b.index.replace(Some(index));
                    b.search_tree();
                }
                Ok((root, Source::Folder(listing))) => {
                    b.root.replace(Some(root));
                    let mut extra = String::new();
                    if listing.limited {
                        extra.push_str(" · first 10k entries");
                    }
                    if listing.skipped != 0 {
                        extra.push_str(&format!(" · {} skipped", listing.skipped));
                    }
                    b.suffix.replace(Some(extra));
                    b.populate(listing.entries);
                    b.count();
                }
                Err(message) => {
                    b.status.set_text(&message);
                    b.status.set_tooltip_text(Some(&message));
                }
            }
        });
    }
    fn choice(&self, entry: &Entry) -> Option<Selection> {
        Some(Selection {
            root: self.root.borrow().as_ref()?.clone(),
            relative: self.dir.borrow().join(&entry.name),
            location: entry.hit.as_ref().map(|h| (h.line, h.version)),
        })
    }
    fn row(self: &Rc<Self>, entry: &Entry) -> gtk::Box {
        let row = gtk::Box::new(H, 8);
        row.set_tooltip_text(Some(&entry.name));
        row.append(&icons::icon(entry.icon()));
        if let Some(hit) = entry.hit.as_ref() {
            row.append(&hit.widget(&entry.name));
        } else if let Some((parent, file)) = entry.name.rsplit_once('/') {
            let lines = gtk::Box::new(V, 0);
            lines.set_margin_top(3);
            lines.set_margin_bottom(3);
            let name = ui::short(file);
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let path = ui::short(parent);
            path.add_css_class("minor");
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            lines.append(&name);
            lines.append(&path);
            row.append(&lines);
        } else {
            let name = ui::short(&entry.name);
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            row.append(&name);
        }
        if entry.folder {
            row.add_css_class("folder-row");
            row.append(&icons::icon("go-next-symbolic"));
        } else if let Some(sel) = self.choice(entry) {
            row.prepend(&self.checkbox(sel.clone()));
            let attach = icon(
                "mail-attachment-symbolic",
                "Attach the entire file to this chat",
            );
            let weak = Rc::downgrade(self);
            attach.connect_clicked(move |_| {
                if let Some(b) = weak.upgrade() {
                    b.submit_one(sel.clone());
                }
            });
            row.append(&attach);
        }
        row
    }
    fn submit_one(self: &Rc<Self>, mut file: Selection) {
        let items = self.picks.items.borrow();
        if let Some((_, checked)) = items.iter().find(|(_, s)| s.relative == file.relative) {
            if checked.location.is_none() {
                self.feedback("Checking file. Try again shortly.", false);
                return;
            }
            file = checked.clone();
        }
        self.submit(vec![file]);
    }

    fn submit(self: &Rc<Self>, files: Vec<Selection>) {
        if self.picks.busy.replace(true) {
            return;
        }
        self.sync_picks();
        self.feedback("Reading files…", false);
        let paths: Vec<_> = files.iter().map(|s| s.relative.clone()).collect();
        let (reply, result) = futures_channel::oneshot::channel();
        emit(&self.tx, Event::AttachWorkspace(Request { files, reply }));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let out = result.await;
            if let Some(b) = weak.upgrade() {
                b.picks.busy.set(false);
                let result = out.unwrap_or_else(|_| Err("Draft changed. Try again.".into()));
                if result.is_ok() {
                    b.picks
                        .items
                        .borrow_mut()
                        .retain(|(_, s)| !paths.contains(&s.relative));
                }
                b.sync_picks();
                match result {
                    Ok(0) => b.feedback("Already in draft", false),
                    Ok(1) => b.feedback("1 file added to draft", false),
                    Ok(n) => b.feedback(&format!("{n} files added to draft"), false),
                    Err(message) => b.feedback(&message, true),
                }
            }
        });
    }
    fn activate(self: &Rc<Self>, i: u32) {
        let Some(value) = self.visible.item(i).and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = value.borrow::<Entry>();
        let Some(choice) = self.choice(&entry) else {
            return;
        };
        if entry.folder {
            self.scan(choice.relative, true);
        } else {
            self.selected.replace(Some(choice.clone()));
            self.folder.set_visible(false);
            self.filter_files.set_visible(false);
            self.attach.set_visible(true);
            self.up.set_sensitive(true);
            self.up.set_tooltip_text(Some("Back to folder"));
            (self.show)(Some(choice));
            self.up.grab_focus();
        }
    }
    fn back(self: &Rc<Self>) {
        if self.selected.take().is_some() {
            self.folder.set_visible(true);
            self.filter_files
                .set_visible(self.tree.is_active() || self.text.is_active());
            self.attach.set_visible(false);
            self.up
                .set_sensitive(!self.dir.borrow().as_os_str().is_empty());
            self.up.set_tooltip_text(Some("Parent folder"));
            (self.show)(None);
            self.list.grab_focus();
        } else {
            let parent = self.dir.borrow().parent().map(Path::to_path_buf);
            if let Some(parent) = parent {
                self.scan(parent, true);
            }
        }
    }
}
fn copy_path(button: &gtk::Button, path: &Path) {
    if let Some(text) = path.to_str() {
        button.clipboard().set_text(text);
        button.add_css_class("copied");
        let weak = button.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(650), move || {
            if let Some(b) = weak.upgrade() {
                b.remove_css_class("copied");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::fs::symlink};
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("files-test-{}", glib::uuid_string_random()));
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join("src")).unwrap();
            fs::write(path.join("src/a.rs"), "original").unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn listing_and_filter() {
        let Fixture(ref base) = Fixture::new();
        fs::write(base.join(".hidden"), "").unwrap();
        fs::write(base.join("Bar.rs"), "").unwrap();
        symlink("src", base.join("link")).unwrap();
        let root = Root::new(base.clone()).unwrap();
        let items = list(&root, Path::new("")).unwrap();
        assert_eq!(items.skipped, 1);
        assert_eq!(items.entries[0].name, "src");
        assert!(!Criteria::default().shows(&items.entries[1]));
        let criteria = Criteria {
            needle: "bar".into(),
            hidden: false,
        };
        assert!(criteria.shows(&items.entries[2]));
    }
    #[test]
    fn tree_scope_links_hidden_and_skips() {
        let Fixture(ref base) = Fixture::new();
        let root = Root::new(base.clone()).unwrap();
        for dir in ["target", ".git", "src/tests", "src/.notes"] {
            fs::create_dir(base.join(dir)).unwrap();
            fs::write(base.join(dir).join("A.rs"), "").unwrap();
        }
        fs::write(base.join("src/unreadable\nname"), "").unwrap();
        symlink("src", base.join("link")).unwrap();
        symlink("..", base.join("src/back")).unwrap();
        symlink("a.rs", base.join("src/link.rs")).unwrap();
        let guard = Arc::new(());
        let scan = |dir: &str, hidden| {
            tree::Index::build(&root, Path::new(dir), hidden, Arc::downgrade(&guard)).unwrap()
        };
        let index = scan("", false);
        let all = Patterns::default();
        let ticket = Arc::downgrade(&guard);
        let (files, status) = index.search("", &all, &ticket);
        assert_eq!(
            files.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["src/a.rs", "src/tests/A.rs"]
        );
        assert_eq!(status, "2 files · 5 skipped");
        assert_eq!(
            index.search("tests/a", &all, &ticket).0[0].name,
            "src/tests/A.rs"
        );
        assert_eq!(scan("", true).search("a.rs", &all, &ticket).0.len(), 3);
        assert_eq!(
            scan("target", false).search("", &all, &ticket).0[0].name,
            "A.rs"
        );
        assert_eq!(
            scan("src", true).search(".notes", &all, &ticket).0[0].name,
            ".notes/A.rs"
        );
        assert!(tree::Index::build(&root, Path::new(""), true, std::sync::Weak::new()).is_err());
    }
    #[test]
    fn text_matches_are_literal_lines_with_escaped_original_text() {
        let Fixture(ref base) = Fixture::new();
        fs::write(
            base.join("src/a.rs"),
            "first\r\n<ZÓŁW.*> & zółw.*\r\nZółwABC\n\nzółw.*",
        )
        .unwrap();
        let root = Root::new(base.clone()).unwrap();
        let guard = Arc::new(());
        let (rows, status) = contents::search(
            &root,
            Path::new("src"),
            false,
            "zółw.*",
            &Patterns::default(),
            Arc::downgrade(&guard),
        )
        .unwrap();
        assert_eq!(status, "2 lines · 1 file searched");
        let lines: Vec<_> = rows.iter().map(|r| r.hit.as_ref().unwrap().line).collect();
        assert_eq!(lines, [2, 5]);
        let hit = rows[0].hit.as_ref().unwrap();
        let selection = Selection {
            root,
            relative: "src/a.rs".into(),
            location: Some((hit.line, hit.version)),
        };
        assert_eq!(selection.line(), 2);
        assert!(selection.clone().open().is_ok());
        fs::rename(base.join("src/a.rs"), base.join("src/old")).unwrap();
        fs::write(base.join("src/a.rs"), "replacement").unwrap();
        assert!(selection.open().is_err());
    }

    #[test]
    fn text_search_respects_subtree_skips_and_cancellation() {
        let Fixture(ref base) = Fixture::new();
        let root = Root::new(base.clone()).unwrap();
        fs::write(base.join("src/.hidden"), "original").unwrap();
        fs::write(base.join("out"), "original").unwrap();
        fs::write(base.join("src/binary"), "original\0text").unwrap();
        fs::write(base.join("src/unsupported"), b"original\xff").unwrap();
        fs::create_dir(base.join("src/target")).unwrap();
        fs::write(base.join("src/target/out"), "original").unwrap();
        let big = File::create(base.join("src/big")).unwrap();
        big.set_len(512 * 1024 + 1).unwrap();
        symlink("../out", base.join("src/link")).unwrap();
        let guard = Arc::new(());
        let search = |hidden, query: &str| {
            contents::search(
                &root,
                Path::new("src"),
                hidden,
                query,
                &Patterns::default(),
                Arc::downgrade(&guard),
            )
        };
        let (rows, status) = search(false, "original").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "a.rs");
        assert_eq!(status, "1 line · 1 file searched · 5 skipped");
        assert_eq!(search(true, "original").unwrap().0.len(), 2);
        assert!(search(true, "  ").is_err());
        assert!(search(true, &"a".repeat(257)).is_err());
        assert!(
            contents::search(
                &root,
                Path::new("src"),
                true,
                "original",
                &Patterns::default(),
                std::sync::Weak::new()
            )
            .is_err()
        );
        fs::write(base.join("src/a.rs"), "owl\n".repeat(1001)).unwrap();
        let (rows, status) = search(false, "owl").unwrap();
        assert_eq!(rows.len(), 1000);
        assert!(status.starts_with("Partial"));
    }
    #[test]
    fn text_filter_runs_before_reads_and_limits() {
        let Fixture(ref base) = Fixture::new();
        fs::write(base.join("a.log"), "original\n".repeat(1001)).unwrap();
        fs::write(base.join("b.log"), b"original\0").unwrap();
        fs::write(base.join("src/a.test.rs"), "original").unwrap();
        fs::write(base.join("src/.hidden.rs"), "original").unwrap();
        let root = Root::new(base.clone()).unwrap();
        let guard = Arc::new(());
        let (rows, status) = contents::search(
            &root,
            Path::new(""),
            false,
            "original",
            &Patterns::parse("src/**/*.rs, !*.test.rs").unwrap(),
            Arc::downgrade(&guard),
        )
        .unwrap();
        assert_eq!(status, "1 line · 1 file searched");
        assert_eq!(rows[0].name, "src/a.rs");
    }

    #[test]
    fn tree_reports_depth_limit() {
        let Fixture(ref base) = Fixture::new();
        let deep = base.join("d/".repeat(34));
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("deep"), "").unwrap();
        let root = Root::new(base.clone()).unwrap();
        let guard = Arc::new(());
        let index =
            tree::Index::build(&root, Path::new(""), false, Arc::downgrade(&guard)).unwrap();
        assert_eq!(
            index
                .search("deep", &Patterns::default(), &Arc::downgrade(&guard))
                .1,
            "0 files · partial scan"
        );
    }
    #[test]
    fn replaced_workspace_cannot_be_reused() {
        let Fixture(ref base) = Fixture::new();
        let project = base.join("src");
        let root = Root::new(project.clone()).unwrap();
        fs::rename(&project, base.join("old")).unwrap();
        fs::create_dir(&project).unwrap();
        fs::write(project.join("a.rs"), "replacement").unwrap();
        assert!(root.entry(Path::new("a.rs")).is_err());
    }
    #[test]
    fn selection_rejects_symlink_swaps_and_traversal() {
        let Fixture(ref base) = Fixture::new();
        let root = Root::new(base.clone()).unwrap();
        let choice = |path: &str| Selection {
            root: root.clone(),
            relative: path.into(),
            location: None,
        };
        for path in ["../src/a.rs", "/src/a.rs", "src", ""] {
            assert!(choice(path).open().is_err());
        }
        let (_, mut input) = choice("src/a.rs").open().unwrap();
        fs::rename(base.join("src/a.rs"), base.join("b.rs")).unwrap();
        symlink("../b.rs", base.join("src/a.rs")).unwrap();
        assert!(choice("src/a.rs").open().is_err());
        symlink("src", base.join("link")).unwrap();
        assert!(root.entry(Path::new("link")).is_err());
        let mut contents = String::new();
        input.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "original");
    }
}
