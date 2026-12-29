//! Storage preferences for automatic, non-project chats. Explicit project
//! folders and resumed conversations never pass through this allocator.
use crate::{
    Event, Sender, emit,
    press::{self, Style},
    ui::label,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gio, glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    os::{fd::AsRawFd, unix::fs::DirBuilderExt},
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Debug, Clone)]
struct Mount {
    id: u64,
    point: PathBuf,
    device: Option<PathBuf>,
    kind: String,
    writable: bool,
}
fn unescape(path: &str) -> String {
    // Linux escapes whitespace and literal backslashes even in mountinfo.
    path.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}
fn parse_mounts(raw: &str) -> Vec<Mount> {
    raw.lines()
        .filter_map(|line| {
            let (fields, tail) = line.split_once(" - ")?;
            let mut f = fields.split_ascii_whitespace();
            let id = f.next()?.parse().ok()?;
            let point = PathBuf::from(unescape(f.nth(3)?));
            let writable = f.next()?.split(',').any(|s| s == "rw");
            let mut t = tail.split_ascii_whitespace();
            let kind = t.next()?.to_owned();
            let source = t.next()?;
            let device = source
                .starts_with("/dev/")
                .then(|| PathBuf::from(unescape(source)));
            Some(Mount {
                id,
                point,
                device,
                kind,
                writable,
            })
        })
        .collect()
}
fn mounts() -> Result<Vec<Mount>, String> {
    let bytes = fs::read("/proc/self/mountinfo")
        .map_err(|e| format!("Cannot check mounted drives. {e}"))?;
    Ok(parse_mounts(&String::from_utf8_lossy(&bytes)))
}
fn writable(path: &Path) -> bool {
    gio::File::for_path(path)
        .query_info(
            "access::can-write,access::can-execute",
            gio::FileQueryInfoFlags::NONE,
            None::<&gio::Cancellable>,
        )
        .is_ok_and(|info| info.boolean("access::can-write") && info.boolean("access::can-execute"))
}
fn writable_drive(point: &Path) -> bool {
    let base = point.join("Codex");
    match fs::symlink_metadata(&base) {
        Ok(meta) => meta.is_dir() && writable(&base),
        Err(e) if e.kind() == io::ErrorKind::NotFound => writable(point),
        _ => false,
    }
}
impl Mount {
    fn identity(&self) -> Option<String> {
        // Prefer a stable filesystem UUID so /dev/sdX reassignment is harmless.
        let dev = self.device.as_ref()?;
        let target = fs::canonicalize(dev).unwrap_or_else(|_| dev.clone());
        if let Ok(entries) = fs::read_dir("/dev/disk/by-uuid") {
            for entry in entries.flatten() {
                if fs::canonicalize(entry.path()).ok().as_ref() == Some(&target) {
                    return Some(format!("uuid:{}", entry.file_name().to_string_lossy()));
                }
            }
        }
        Some(format!("device:{}", target.display()))
    }
    fn visible(&self) -> bool {
        if !self.writable || self.point == Path::new("/") {
            return false;
        }
        if ["/mnt", "/media", "/run/media"]
            .iter()
            .any(|base| self.point.starts_with(base))
        {
            return true;
        }
        self.device.is_some()
            && self.point.components().count() == 2
            && ![
                "/boot", "/usr", "/home", "/var", "/etc", "/tmp", "/opt", "/root",
            ]
            .iter()
            .any(|p| self.point == Path::new(p))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Location {
    Home,
    Mounted {
        base: PathBuf,
        point: PathBuf,
        identity: Option<String>,
        drive: bool,
    },
}
fn config() -> PathBuf {
    glib::user_config_dir().join("codex-native/workspaces.json")
}
fn show_error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Location {
    fn root(&self) -> PathBuf {
        match self {
            Self::Home => glib::home_dir().join("Documents/Codex"),
            Self::Mounted {
                base, drive: true, ..
            } => base.join("Codex"),
            Self::Mounted { base, .. } => base.clone(),
        }
    }
    fn for_drive(m: &Mount) -> Self {
        Self::Mounted {
            base: m.point.clone(),
            point: m.point.clone(),
            identity: m.identity(),
            drive: true,
        }
    }
    fn folder(path: &Path) -> Result<Self, String> {
        let base = fs::canonicalize(path).map_err(show_error)?;
        if !base.is_dir() || base.to_str().is_none() {
            return Err("Choose an existing local folder.".into());
        }
        if !writable(&base) {
            return Err("Choose a folder you can write to.".into());
        }
        let mounted = mounts()?;
        let m = mounted
            .iter()
            .filter(|m| base.starts_with(&m.point))
            .max_by_key(|m| m.point.components().count())
            .ok_or("Cannot identify the selected drive.")?;
        Ok(Self::Mounted {
            base,
            point: m.point.clone(),
            identity: m.identity(),
            drive: false,
        })
    }
    fn parse(data: &[u8]) -> Result<Self, String> {
        let doc: Value = serde_json::from_slice(data).map_err(show_error)?;
        if doc["mode"] == "home" {
            return Ok(Self::Home);
        }
        let base = PathBuf::from(doc["base"].as_str().ok_or("Missing workspace location.")?);
        let point = PathBuf::from(doc["mount"].as_str().ok_or("Missing drive location.")?);
        let drive = doc["mode"] == "drive";
        if (!drive && doc["mode"] != "folder")
            || !point.is_absolute()
            || !base.starts_with(&point)
            || (drive && base != point)
        {
            return Err("Invalid workspace location.".into());
        }
        Ok(Self::Mounted {
            base,
            point,
            identity: doc["identity"].as_str().map(str::to_owned),
            drive,
        })
    }
    fn data(&self) -> Value {
        match self {
            Self::Home => json!({"mode":"home"}),
            Self::Mounted {
                base,
                point,
                identity,
                drive,
            } => {
                json!({"mode":if *drive{"drive"}else{"folder"},"base":base,"mount":point,"identity":identity})
            }
        }
    }
    fn load() -> Result<Self, String> {
        match fs::read(config()) {
            Ok(data) => Self::parse(&data),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::Home),
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self) -> Result<(), String> {
        if !matches!(self, Self::Home) {
            self.open_base()?;
        }
        let path = config();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().unwrap())
            .map_err(show_error)?;
        glib::file_set_contents_full(
            path,
            self.data().to_string().as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(show_error)
    }

    fn open_base(&self) -> Result<fs::File, String> {
        let Self::Mounted {
            base,
            point,
            identity,
            ..
        } = self
        else {
            let root = self.root();
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&root)
                .map_err(show_error)?;
            return fs::File::open(root).map_err(show_error);
        };
        let missing = format!(
            "Workspace drive unavailable at {}. Reconnect it or change workspace storage.",
            point.display()
        );
        let mounted = mounts()?;
        let m = mounted
            .iter()
            .rev()
            .find(|m| m.point == *point)
            .ok_or_else(|| missing.clone())?;
        if identity.is_some() && *identity != m.identity() {
            return Err(missing);
        }
        if !m.writable {
            return Err(format!("The drive at {} is read only.", point.display()));
        }
        let dir =
            fs::File::open(base).map_err(|e| format!("Cannot open {}. {e}", base.display()))?;
        if !dir.metadata().map_err(show_error)?.is_dir() || mount_id(&dir)? != m.id {
            return Err(missing);
        }
        let can_write = if matches!(self, Self::Mounted { drive: true, .. }) {
            writable_drive(base)
        } else {
            writable(base)
        };
        if !can_write {
            return Err("Choose a writable workspace folder.".into());
        }
        Ok(dir)
    }

    fn allocate(&self) -> Result<PathBuf, String> {
        let date = glib::DateTime::now_local()
            .and_then(|d| d.format("%Y-%m-%d"))
            .map_err(show_error)?;
        let base = self.open_base()?;
        // Anchor directory creation to the checked mount. Unplugging a disk
        // must never redirect writes to its now-empty mountpoint on '/'.
        let root = if matches!(self, Self::Mounted { drive: true, .. }) {
            child_dir(&base, "Codex")?
        } else {
            base
        };
        let dated = child_dir(&root, &date)?;
        let name = format!("chat-{}", &glib::uuid_string_random()[..12]);
        let dir = fd_path(&dated).join(&name);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(show_error)?;
        let path = self.root().join(date.as_str()).join(name);
        if fs::canonicalize(&dir).map_err(show_error)?
            != fs::canonicalize(&path).map_err(show_error)?
        {
            return Err("The workspace drive changed. Check its location before sending.".into());
        }
        Ok(path)
    }
}
fn fd_path(dir: &fs::File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}
fn mount_id(dir: &fs::File) -> Result<u64, String> {
    let info =
        fs::read_to_string(format!("/proc/self/fdinfo/{}", dir.as_raw_fd())).map_err(show_error)?;
    info.lines()
        .find_map(|s| s.strip_prefix("mnt_id:")?.trim().parse().ok())
        .ok_or_else(|| "Cannot verify the workspace drive.".into())
}
fn child_dir(parent: &fs::File, name: &str) -> Result<fs::File, String> {
    let path = fd_path(parent).join(name);
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.to_string());
    }
    if !fs::symlink_metadata(&path).map_err(show_error)?.is_dir() {
        return Err(format!("{name} must be a directory, not a file or link."));
    }
    let dir = fs::File::open(&path).map_err(show_error)?;
    if mount_id(&dir)? != mount_id(parent)? {
        return Err("Workspace subfolder is on another drive.".into());
    }
    Ok(dir)
}

type OnChange = Box<dyn Fn(&Path)>;
#[derive(Clone, Copy)]
struct Budget {
    epoch: u64,
    mode: u32,
    meter: crate::usage::Meter,
    limit: Option<u64>,
    used: u64,
    enabled: bool,
    display: u32,
}

struct Settings {
    dialog: gtk::glib::WeakRef<gtk::Window>,
    current: RefCell<Result<Location, String>>,
    changed: RefCell<Option<OnChange>>,
    budget: Cell<Budget>,
    remember: Cell<(u64, Option<bool>)>,
    tx: Sender,
}
pub struct Workspaces {
    pub button: gtk::Button,
    settings: Rc<Settings>,
}
impl Workspaces {
    pub fn new(parent: &gtk::ApplicationWindow, tx: &Sender) -> Self {
        let button = crate::icons::button("preferences-system-symbolic");
        button.set_tooltip_text(Some("Settings · Workspace storage and chat budgets"));
        button.add_css_class("section");
        let css = gtk::CssProvider::new();
        css.load_from_string("
            .storage-tabs button { border:1px solid #216c41; color:#abcbab; min-height:25px; padding:4px 12px; }
            .storage-tabs button:checked { background:#86ee76; color:#031c10; }
            .storage-tabs button label { font-size:13px; font-weight:700; }
            .budget-page spinbutton { color:#f4f1d9; background:#092c1a; border:1px solid #216c41; border-radius:0; }
            .budget-page spinbutton text { padding:4px 9px; }
            .budget-page spinbutton button { color:#86ee76; border-left:1px solid #216c41; }
            .budget-page spinbutton:focus-within { border-color:#86ee76; }
            .budget-page spinbutton:disabled { opacity:0.55; }
        ");
        gtk::style_context_add_provider_for_display(
            &button.display(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
        let settings = Rc::new(Settings {
            dialog: Default::default(),
            current: RefCell::new(Location::load()),
            changed: RefCell::new(None),
            tx: tx.clone(),
            remember: Cell::new((0, None)),
            budget: Cell::new(Budget {
                epoch: 0,
                mode: 0,
                meter: Default::default(),
                limit: None,
                used: 0,
                enabled: true,
                display: 0,
            }),
        });
        let parent = parent.downgrade();
        let state = settings.clone();
        button.connect_clicked(move |_| {
            if let Some(window) = parent.upgrade() {
                dialog(&window, state.clone());
            }
        });
        Self { button, settings }
    }
    pub fn editing_settings(&self) -> bool {
        self.settings
            .dialog
            .upgrade()
            .is_some_and(|w| w.is_visible())
    }
    // The open dialog keeps its own draft so token notifications cannot
    // reset an in-progress edit.
    pub fn set_budget(
        &self,
        settings: &crate::budget::Settings,
        meter: crate::usage::Meter,
        limit: Option<u64>,
        used: u64,
        enabled: bool,
        epoch: u64,
    ) {
        self.settings.budget.set(Budget {
            epoch,
            mode: settings.mode,
            meter,
            limit,
            used,
            enabled,
            display: settings.display,
        });
    }
    pub fn set_remember(&self, login: u64, on: Option<bool>) {
        self.settings.remember.set((login, on));
    }
    pub fn allocate(&self) -> Result<PathBuf, String> {
        self.settings
            .current
            .borrow()
            .as_ref()
            .map_err(|e| format!("Check workspace storage. {e}"))?
            .allocate()
    }
    pub fn root(&self) -> PathBuf {
        self.settings
            .current
            .borrow()
            .as_ref()
            .map(Location::root)
            .unwrap_or_else(|_| Location::Home.root())
    }
    pub fn connect_changed(&self, callback: impl Fn(&Path) + 'static) {
        self.settings.changed.replace(Some(Box::new(callback)));
    }
}

fn action(text: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &label(text, "action"), style);
    b
}
fn note(class: &str) -> gtk::Label {
    let l = label("", class);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(55);
    l
}
fn tokens(value: u64) -> String {
    let digits = value.to_string();
    let mut printed = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            printed.push(',');
        }
        printed.push(c);
    }
    printed
}

fn spin(min: u64, max: u64, initial: u64) -> gtk::SpinButton {
    let input = gtk::SpinButton::with_range(min as f64, max as f64, 1.);
    input.set_numeric(true);
    input.set_width_chars(10);
    input.set_value(initial.clamp(min, max) as f64);
    input
}

fn budget_row(parent: &gtk::Box, caption: &str, field: &impl IsA<gtk::Widget>) {
    let row = gtk::Box::new(Horizontal, 10);
    let l = label(caption, "title");
    l.set_hexpand(true);
    l.set_mnemonic_widget(Some(field));
    row.append(&l);
    row.append(field);
    parent.append(&row);
}

struct BudgetFields {
    mode: gtk::DropDown,
    reserve: gtk::SpinButton,
    limit: gtk::SpinButton,
    display: gtk::DropDown,
}
impl BudgetFields {
    fn new(stack: &gtk::Stack, initial: Budget) -> Self {
        let page = gtk::Box::new(Vertical, 7);
        page.add_css_class("budget-page");
        stack.add_titled(&page, Some("budget"), "Chat budgets");
        page.append(&label("THIS CODEX CHAT", "section"));
        let display = gtk::DropDown::from_strings(&[
            "Auto (weekly on Pro)",
            "Weekly only",
            "Both · weekly on right",
            "Short window only",
            "Both · short on right",
        ]);
        display.set_selected(initial.display.min(4));
        display.set_tooltip_text(Some(
            "Bars show the percentage left. The right bar carries this chat's stopper.",
        ));
        budget_row(
            &page,
            "Account windows",
            &press::plate(&display, &display, Style::Field),
        );
        let reserve = spin(0, 100, initial.meter.reserve.map_or(0, |r| r.left as u64));
        reserve.set_tooltip_text(Some("Stop when the shared account allowance falls to this percentage. Zero clears the stopper."));
        budget_row(&page, "Stop at % left", &reserve);
        let explain_reserve = note("minor");
        let explain = {
            let meter = initial.meter;
            let info = explain_reserve.clone();
            move |mode: u32, spin: &gtk::SpinButton| {
                let floor = spin.value_as_int() as u32;
                let key = if mode == initial.display {
                    meter.reserve.map(|r| r.window)
                } else {
                    None
                };
                let selected = if let Some(key) = key {
                    meter.lookup(key)
                } else {
                    meter.right(mode).map(|p| p.0)
                };
                spin.set_sensitive(
                    initial.enabled && (selected.is_some() || meter.reserve.is_some()),
                );
                let caption = if !initial.enabled {
                    "ChatGPT web chats cannot be stopped by this client.".into()
                } else if let Some(w) = selected {
                    let left = w.left();
                    let text = if floor == 0 && meter.reserve.is_some() {
                        "Saving zero removes this chat’s stopper.".to_string()
                    } else if floor == 0 {
                        "No stopper. Drag the right edge or type a percentage.".to_string()
                    } else if floor >= left {
                        "Stop now. Lower the stopper to allow more work.".to_string()
                    } else {
                        format!("Allow {} more points of shared usage.", left - floor)
                    };
                    format!(
                        "{} · {text}",
                        w.detail("Codex")
                            .split(" · reset")
                            .next()
                            .unwrap_or_default()
                    )
                } else {
                    "No reading for this window. A saved stopper can be cleared with 0.".into()
                };
                info.set_text(&caption);
            }
        };
        explain(initial.display, &reserve);
        let refresh = explain.clone();
        let field = reserve.clone();
        display.connect_selected_notify(move |d| {
            // Showing a second rail must not silently clear the current floor.
            let keep = initial.meter.reserve.filter(|r| {
                d.selected() == initial.display
                    || initial
                        .meter
                        .right(d.selected())
                        .is_some_and(|(_, key)| key == r.window)
            });
            field.set_value(keep.map_or(0., |r| f64::from(r.left)));
            refresh(d.selected(), &field);
        });
        let picker = display.downgrade();
        reserve.connect_value_changed(move |v| {
            if let Some(d) = picker.upgrade() {
                explain(d.selected(), v);
            }
        });
        page.append(&explain_reserve);
        let limit = spin(0, 100_000_000, initial.limit.unwrap_or(0));
        limit.set_sensitive(initial.enabled);
        limit.set_tooltip_text(Some(
            "Enter a token count from 0 to 100,000,000. Zero disables the limit.",
        ));
        budget_row(&page, "Token limit", &limit);
        let hint = note("minor");
        let limit_note = move |field: &gtk::SpinButton, hint: &gtk::Label| {
            let cap = field.value_as_int() as u64;
            if cap == 0 {
                hint.set_text("Optional token cap. Set 0 for no token cap.");
            } else if cap <= initial.used {
                hint.set_text("This chat has already reached the selected limit.");
            } else {
                hint.set_text(&format!(
                    "{} tokens left at this limit. Set 0 for unlimited.",
                    tokens(cap - initial.used)
                ));
            }
        };
        limit_note(&limit, &hint);
        hint.set_visible(initial.enabled);
        page.append(&hint);
        limit.connect_value_changed(move |v| limit_note(v, &hint));

        page.append(&label("ALL CODEX CHATS", "section"));
        let mode = gtk::DropDown::from_strings(&[
            "Stop immediately",
            "Stop gracefully",
            "Finish current step",
        ]);
        mode.set_selected(initial.mode.min(2));
        budget_row(
            &page,
            "At the limit",
            &press::plate(&mode, &mode, Style::Field),
        );
        let detail = note("minor");
        let explain = |m: u32| match m {
            1 => "Ask for a handoff. Stop after at most 60 seconds.",
            2 => "Finish just this step. Stop after at most 20 seconds.",
            _ => "Stop as soon as Codex reports the limit was reached.",
        };
        detail.set_text(explain(mode.selected()));
        page.append(&detail);
        mode.connect_selected_notify(move |m| detail.set_text(explain(m.selected())));
        let shared = note("minor");
        shared.set_text("Usage is shared across chats. A stop takes effect on the next reading. Either limit can stop this chat.");
        page.append(&shared);
        Self {
            mode,
            reserve,
            limit,
            display,
        }
    }
    fn save(&self, tx: &Sender, initial: Budget) {
        self.reserve.update();
        self.limit.update();
        let n = self.limit.value_as_int() as u64;
        let cap = if initial.enabled {
            (n > 0).then_some(n)
        } else {
            initial.limit
        };
        emit(
            tx,
            Event::BudgetSettings(
                initial.epoch,
                self.mode.selected(),
                {
                    let mode = self.display.selected();
                    let left = self.reserve.value_as_int() as u32;
                    let old = initial
                        .meter
                        .reserve
                        .filter(|_| mode == initial.display)
                        .map(|r| r.window);
                    let window = old.or_else(|| initial.meter.right(mode).map(|p| p.1));
                    window
                        .filter(|_| left > 0)
                        .map(|window| crate::usage::Reserve { window, left })
                },
                cap,
                self.display.selected(),
            ),
        );
    }
}

fn dialog(parent: &gtk::ApplicationWindow, state: Rc<Settings>) {
    let win = gtk::Window::builder()
        .title("Settings")
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(510)
        .resizable(false)
        .build();
    state.dialog.set(Some(&win));
    let shell = gtk::Box::new(Vertical, 10);
    shell.set_margin_start(22);
    shell.set_margin_end(22);
    shell.set_margin_top(16);
    shell.set_margin_bottom(16);
    let stack = gtk::Stack::new();
    let tabs = gtk::StackSwitcher::new();
    tabs.add_css_class("storage-tabs");
    tabs.set_stack(Some(&stack));
    tabs.set_halign(gtk::Align::Fill);
    shell.append(&tabs);
    shell.append(&stack);
    let body = gtk::Box::new(Vertical, 12);
    stack.add_titled(&body, Some("storage"), "Workspace storage");
    let budget = state.budget.get();
    let fields = BudgetFields::new(&stack, budget);
    body.append(&label("WORKSPACE STORAGE", "section"));
    let intro = note("minor");
    intro.set_text("New chats without a project get a dated folder on first send. Existing chats and project folders stay where they are.");
    body.append(&intro);
    let initial = state.current.borrow().clone();
    let mut choices = vec![Location::Home];
    let mut names = vec!["Home · Documents / Codex".to_owned()];
    for m in mounts()
        .unwrap_or_default()
        .iter()
        .filter(|m| m.visible() && writable_drive(&m.point))
    {
        let choice = Location::for_drive(m);
        if choices.contains(&choice) {
            continue;
        }
        let path = m.point.to_string_lossy();
        names.push(format!(
            "{} · {}",
            path.chars().take(40).collect::<String>(),
            m.kind
        ));
        choices.push(choice);
    }
    let standard = choices.len();
    let selected = initial
        .as_ref()
        .map(|loc| choices.iter().position(|v| v == loc).unwrap_or(standard))
        .unwrap_or(0);
    let chosen = Rc::new(RefCell::new(initial.clone().unwrap_or(Location::Home)));
    let original = chosen.borrow().clone();
    if selected == standard {
        names.push("Saved folder".into());
    }
    let list = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let menu = gtk::DropDown::builder().model(&list).build();
    menu.set_selected(selected as u32);
    menu.set_hexpand(true);
    let browse = action("BROWSE", Style::Key);
    let row = gtk::Box::new(Horizontal, 10);
    let plate = press::plate(&menu, &menu, Style::Field);
    plate.set_hexpand(true);
    row.append(&plate);
    row.append(&browse);
    body.append(&row);

    body.append(&label("SAVE NEW CHATS IN", "section"));
    let path = note("title");
    path.set_selectable(true);
    path.set_text(&chosen.borrow().root().to_string_lossy());
    body.append(&path);
    let error = note("error");
    if let Err(e) = initial {
        error.set_text(&format!("Cannot read saved storage settings. {e}"));
    } else if selected == standard
        && let Err(e) = chosen.borrow().open_base()
    {
        error.set_text(&e);
    }
    body.append(&error);
    let (login, stored) = state.remember.get();
    body.append(&label("ON RESTART", "section"));
    let remember = gtk::CheckButton::with_label("Remember last Codex chat");
    remember.set_sensitive(stored.is_some());
    remember.set_active(stored.unwrap_or(false));
    body.append(&remember);
    let summary = note("minor");
    summary.set_text(if stored.is_some() {
        "Save the chat ID and reading position on this device. Choose Last chat or press Alt ← when you return. Turn off to delete the saved position."
    } else {
        "Sign in to ChatGPT to save a reading position for this workspace."
    });
    body.append(&summary);
    let updates = crate::updates::controls();
    crate::alerts::controls(&updates);
    crate::text_size::controls(&updates);
    stack.add_titled(&updates, Some("updates"), "App");
    let actions = gtk::Box::new(Horizontal, 10);
    actions.set_halign(gtk::Align::End);
    let cancel = action("CANCEL", Style::Key);
    let save = action("SAVE", Style::Primary);
    actions.append(&cancel);
    actions.append(&save);
    shell.append(&actions);
    win.set_child(Some(&shell));

    let custom = Rc::new(RefCell::new(if selected == standard {
        Some(chosen.borrow().clone())
    } else {
        None
    }));
    let current = chosen.clone();
    let display = path.clone();
    let warning = error.clone();
    let custom_value = custom.clone();
    menu.connect_selected_notify(move |m| {
        let idx = m.selected() as usize;
        let loc = choices
            .get(idx)
            .cloned()
            .or_else(|| custom_value.borrow().clone());
        if let Some(loc) = loc {
            display.set_text(&loc.root().to_string_lossy());
            warning.set_text("");
            current.replace(loc);
        }
    });
    let parent = win.downgrade();
    let current = chosen.clone();
    let warning = error.clone();
    browse.connect_clicked(move |_| {
        let select = gtk::FileDialog::builder()
            .title("Choose a workspace folder")
            .accept_label("Use folder")
            .build();
        let (current, custom, path, warning, menu) = (
            current.clone(),
            custom.clone(),
            path.clone(),
            warning.clone(),
            menu.clone(),
        );
        let list = list.clone();
        select.select_folder(
            parent.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |result| match result {
                Ok(file) => {
                    let result = file
                        .path()
                        .ok_or_else(|| "Choose a local folder.".to_owned())
                        .and_then(|p| Location::folder(&p));
                    match result {
                        Ok(loc) => {
                            path.set_text(&loc.root().to_string_lossy());
                            current.replace(loc.clone());
                            custom.replace(Some(loc));
                            warning.set_text("");
                            if list.n_items() == standard as u32 {
                                list.append("Custom folder");
                            }
                            menu.set_selected(standard as u32);
                        }
                        Err(e) => warning.set_text(&e),
                    }
                }
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled) => {}
                Err(e) => warning.set_text(&e.to_string()),
            },
        );
    });
    let weak = win.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close();
        }
    });
    let weak = win.downgrade();
    save.connect_clicked(move |_| {
        let loc = chosen.borrow().clone();
        if loc != original {
            if let Err(e) = loc.save() {
                stack.set_visible_child_name("storage");
                error.set_text(&format!("Cannot save location. {e}"));
                return;
            }
            let _ = state.current.replace(Ok(loc.clone()));
            if let Some(callback) = state.changed.borrow().as_ref() {
                callback(&loc.root());
            }
        }
        fields.save(&state.tx, budget);
        if stored.is_some_and(|on| on != remember.is_active()) {
            emit(&state.tx, Event::RememberChat(login, remember.is_active()));
        }
        if let Some(w) = weak.upgrade() {
            w.close();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = win.downgrade();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gtk::gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_counts_are_readable_at_each_scale() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1000), "1,000");
        assert_eq!(tokens(100_000_000), "100,000,000");
    }
    #[test]
    fn escaped_mount_points_and_read_only_volumes() {
        let m = parse_mounts(
            r"87 55 8:17 / /run/media/user/Work\040SSD rw,nosuid shared:62 - ext4 /dev/sdb1 rw
88 55 8:18 / /mnt/Archive ro,nosuid - ext4 /dev/sdb2 ro",
        );
        assert_eq!(m[0].point, Path::new("/run/media/user/Work SSD"));
        assert!(m[0].visible());
        assert!(!m[1].visible());
        assert_eq!(
            Location::for_drive(&m[0]).root(),
            Path::new("/run/media/user/Work SSD/Codex")
        );
    }
    #[test]
    fn saved_disk_missing_does_not_create_mount_point() {
        let base = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let target = Location::Mounted {
            base: base.clone(),
            point: base.clone(),
            identity: None,
            drive: true,
        };
        assert_eq!(
            Location::parse(&serde_json::to_vec(&target.data()).unwrap()).unwrap(),
            target
        );
        assert!(target.allocate().is_err());
        assert!(!base.exists());
        assert!(Location::parse(b"{}").is_err());
    }
    #[test]
    fn custom_folder_is_lazy_and_unique() {
        let tmp = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        fs::create_dir(&tmp).unwrap();
        let loc = Location::folder(&tmp).unwrap();
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
        let a = loc.allocate().unwrap();
        let b = loc.allocate().unwrap();
        assert!(a.is_dir() && b.is_dir() && a != b);
        assert!(
            a.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("chat-")
        );
        assert_eq!(a.parent().unwrap().parent().unwrap(), loc.root());
        fs::remove_dir(&a).unwrap();
        fs::remove_dir(&b).unwrap();
        fs::remove_dir(a.parent().unwrap()).unwrap();
        if a.parent() != b.parent() {
            fs::remove_dir(b.parent().unwrap()).unwrap();
        }
        fs::remove_dir(tmp).unwrap();
    }
}
