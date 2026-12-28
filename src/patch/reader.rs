use super::{
    H, fill, icons,
    pages::{Matches, Pages},
    ui,
};
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) fn button(icon: &str, tip: &str) -> gtk::Button {
    let b = icons::button(icon);
    b.set_tooltip_text(Some(tip));
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}

/// The patch owns Ctrl F only while it has focus. Esc closes its search
/// before it closes a Git dialog, even if the user clicked a matching line.
pub(crate) fn captures(window: &gtk::Window, key: gdk::Key) -> bool {
    let focus = GtkWindowExt::focus(window);
    std::iter::successors(focus, |w| w.parent()).any(|w| {
        w.has_css_class("patch")
            && match key {
                gdk::Key::Escape => w.has_css_class("patch-search-open"),
                gdk::Key::f => true,
                gdk::Key::M => w.has_css_class("patch-comments"),
                _ => false,
            }
    })
}

pub(super) struct Reader {
    pages: RefCell<Pages>,
    name: RefCell<String>,
    kind: Cell<&'static str>,
    current: Cell<Option<usize>>,
    hunk: Cell<usize>,
    idx: Cell<usize>,
    hits: RefCell<Matches>,
    view: gtk::TextView,
    nav: gtk::Box,
    page: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    position: gtk::Label,
    status: gtk::Label,
    bar: gtk::Box,
    term: gtk::Entry,
    count: gtk::Label,
    epoch: Cell<u64>,
    pending: Cell<bool>,
}

impl Reader {
    pub fn mount(
        panel: &gtk::Box,
        view: &gtk::TextView,
        position: &gtk::Label,
        status: &gtk::Label,
        find: &gtk::Button,
        up: &gtk::Button,
        down: &gtk::Button,
    ) -> Rc<Self> {
        let nav = gtk::Box::new(H, 4);
        let previous = button("go-previous-symbolic", "Previous page  ·  Alt Page Up");
        let next = button("go-next-symbolic", "Next page  ·  Alt Page Down");
        let page = ui::short("");
        page.add_css_class("minor");
        nav.append(&previous);
        nav.append(&page);
        nav.append(&next);
        panel.append(&nav);
        let bar = gtk::Box::new(H, 3);
        bar.add_css_class("file-find");
        bar.set_visible(false);
        let term = gtk::Entry::builder()
            .placeholder_text("Find in file diff")
            .max_length(512)
            .width_chars(2)
            .hexpand(true)
            .build();
        term.update_property(&[gtk::accessible::Property::Label("Find in file diff")]);
        let prev = button("go-up-symbolic", "Previous match  ·  Shift F3");
        let forward = button("go-down-symbolic", "Next match  ·  F3");
        let close = button("window-close-symbolic", "Close search  ·  Esc");
        let count = ui::label("", "minor");
        bar.append(&term);
        bar.append(&count);
        bar.append(&prev);
        bar.append(&forward);
        bar.append(&close);
        panel.append(&bar);
        panel.add_css_class("searchable-preview");
        let weak = panel.downgrade();
        bar.connect_visible_notify(move |bar| {
            if let Some(panel) = weak.upgrade() {
                if bar.is_visible() {
                    panel.add_css_class("patch-search-open");
                } else {
                    panel.remove_css_class("patch-search-open");
                }
            }
        });
        let reader = Rc::new(Self {
            pages: RefCell::default(),
            name: RefCell::default(),
            kind: Cell::new(""),
            current: Cell::default(),
            hunk: Cell::default(),
            idx: Cell::default(),
            hits: RefCell::default(),
            view: view.clone(),
            nav,
            page,
            previous,
            next,
            position: position.clone(),
            status: status.clone(),
            bar,
            term,
            count,
            epoch: Cell::default(),
            pending: Cell::default(),
        });
        let click = |b: &gtk::Button, f: fn(&Reader)| {
            let weak = Rc::downgrade(&reader);
            b.connect_clicked(move |_| {
                if let Some(r) = weak.upgrade() {
                    f(&r)
                }
            });
        };
        click(find, Self::open);
        click(&close, Self::close);
        click(up, |r| r.change_hunk(true));
        click(down, |r| r.change_hunk(false));
        click(&reader.previous, |r| r.change_page(true));
        click(&reader.next, |r| r.change_page(false));
        click(&prev, |r| r.step(true));
        click(&forward, |r| r.step(false));
        let weak = Rc::downgrade(&reader);
        reader.term.connect_changed(move |_| {
            let Some(r) = weak.upgrade() else { return };
            let n = r.epoch.get() + 1;
            r.epoch.set(n);
            r.pending.set(true);
            let weak = Rc::downgrade(&r);
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                if let Some(r) = weak
                    .upgrade()
                    .filter(|r| r.epoch.get() == n && r.bar.is_visible())
                {
                    r.search();
                }
            });
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let r = reader.clone();
        keys.connect_key_pressed(move |_, k, _, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            match k {
                gdk::Key::f if ctrl && !shift => r.open(),
                gdk::Key::Escape if r.bar.is_visible() => r.close(),
                gdk::Key::F3 if !r.bar.is_visible() => r.open(),
                gdk::Key::F3 => r.step(shift),
                gdk::Key::Return | gdk::Key::KP_Enter if r.term.focus_child().is_some() => {
                    r.step(shift)
                }
                gdk::Key::Up | gdk::Key::Down if alt && !ctrl && !shift => {
                    r.change_hunk(k == gdk::Key::Up)
                }
                gdk::Key::Page_Up | gdk::Key::Page_Down if alt && !ctrl && !shift => {
                    r.change_page(k == gdk::Key::Page_Up)
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        panel.add_controller(keys);
        // A narrow preview replaces the chat. Make its keyboard shortcuts
        // available immediately without stealing focus from a split composer.
        view.connect_map(|view| {
            if view
                .ancestor(gtk::Paned::static_type())
                .and_downcast::<gtk::Paned>()
                .and_then(|p| p.start_child())
                .is_some_and(|chat| !chat.is_mapped())
            {
                view.grab_focus();
            }
        });
        reader
    }

    pub fn load(&self, pages: Pages, name: &str, kind: &'static str) {
        self.kind.set(kind);
        self.pages.replace(pages);
        self.name.replace(name.into());
        self.reset();
    }
    pub(super) fn selected(&self) -> Result<(String, String, String), &'static str> {
        let b = self.view.buffer();
        let (start, end) = b.selection_bounds().unwrap_or_else(|| {
            let at = b.iter_at_offset(b.cursor_position());
            (at, at)
        });
        let (first, last) = super::comment::lines(start.line(), end.line(), end.starts_line());
        let page = self.current.get().ok_or("Choose a file first.")?;
        let (location, text) = self.pages.borrow().excerpt(page, first, last)?;
        Ok((self.name.borrow().clone(), location, text))
    }
    pub fn headers(&self, on: bool) {
        self.pages.borrow_mut().paginate(on);
        self.reset();
    }
    fn reset(&self) {
        self.current.set(None);
        self.render(0);
        self.search();
    }
    fn render(&self, row: usize) {
        let pages = self.pages.borrow();
        let n = pages.hunks.len();
        let i = pages.hunk(row);
        self.hunk.set(i);
        if n > 0 {
            self.position.set_text(&format!("{} / {n}", i + 1));
            self.position
                .set_tooltip_text(Some(&format!("Hunk {} of {n}", i + 1)));
        } else {
            self.position.set_text("");
            self.position.set_tooltip_text(None);
        }
        let status = self.kind.get();
        let location = pages
            .location(i)
            .map_or_else(|| status.to_string(), |s| format!("{s}  ·  {status}"));
        self.status.set_text(&location);
        self.status.set_tooltip_text(Some(&location));
        let page = pages.page(row);
        if self.current.replace(Some(page)) != Some(page) {
            let count = pages.starts.len();
            self.nav.set_visible(count > 1);
            self.previous.set_sensitive(page > 0);
            self.next.set_sensitive(page + 1 < count);
            self.page.set_text(&format!(
                "Page {} / {count}   ·   Alt PgUp / PgDn",
                page + 1
            ));
            fill(&self.view, &pages.display(page), &self.name.borrow());
        }
    }
    fn jump(&self, row: usize, column: i32, fraction: f64) {
        self.render(row);
        let p = self.pages.borrow();
        let local = row - p.starts[p.page(row)];
        let b = self.view.buffer();
        if let Some(target) = b.iter_at_line_index(local as i32, column) {
            b.place_cursor(&target);
            // GTK lays out a new buffer incrementally. An immediate scroll can
            // land hundreds of lines away after changing pages. Align once
            // layout settles, abandoning stale jumps when the cursor moves.
            let offset = target.offset();
            let ticks = Cell::new(0);
            self.view.add_tick_callback(move |view, _| {
                if view.buffer() != b || b.cursor_position() != offset || ticks.get() >= 20 {
                    return glib::ControlFlow::Break;
                }
                ticks.set(ticks.get() + 1);
                let at = view.iter_location(&b.iter_at_offset(offset));
                let mut stable = ticks.get() > 2;
                for (adj, pixel, ratio) in [
                    (view.vadjustment(), at.y(), fraction),
                    (view.hadjustment(), at.x(), 0.12),
                ] {
                    if let Some(adj) = adj {
                        let high = (adj.upper() - adj.page_size()).max(adj.lower());
                        let value =
                            (f64::from(pixel) - ratio * adj.page_size()).clamp(adj.lower(), high);
                        if (adj.value() - value).abs() >= 1. {
                            adj.set_value(value);
                            stable = false;
                        }
                    }
                }
                if stable {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        }
    }
    fn change_hunk(&self, back: bool) {
        let p = self.pages.borrow();
        let n = p.hunks.len();
        if n > 0 {
            let index = (self.hunk.get() + if back { n - 1 } else { 1 }) % n;
            self.jump(p.hunks[index], 0, 0.03);
            self.highlight();
        }
    }
    fn change_page(&self, back: bool) {
        let i = self.current.get().unwrap_or_default();
        let p = self.pages.borrow();
        if let Some(&row) = p.starts.get(if back { i.saturating_sub(1) } else { i + 1 }) {
            self.jump(row, 0, 0.);
            self.highlight();
        }
    }
    fn open(&self) {
        if !self.bar.is_visible() {
            let b = self.view.buffer();
            if let Some((a, z)) = b.selection_bounds()
                && z.offset() - a.offset() <= self.term.max_length()
            {
                let text = b.text(&a, &z, false);
                if !text.contains(['\n', '\r']) {
                    self.term.set_text(&text);
                }
            }
            self.bar.set_visible(true);
            self.search();
        }
        self.term.grab_focus();
        self.term.select_region(0, -1);
    }
    fn close(&self) {
        self.view.grab_focus();
        self.bar.set_visible(false);
        self.hits.replace(Matches::default());
        self.highlight();
    }
    fn search(&self) {
        if !self.bar.is_visible() {
            return;
        }
        self.epoch.set(self.epoch.get() + 1);
        self.pending.set(false);
        let result = self.pages.borrow().find(&self.term.text());
        self.hits.replace(result);
        self.idx.set(0);
        self.reveal();
    }
    fn step(&self, back: bool) {
        if self.pending.get() {
            return self.search();
        }
        let n = self.hits.borrow().ranges.len();
        if n > 0 {
            self.idx
                .set((self.idx.get() + if back { n - 1 } else { 1 }) % n);
            self.reveal();
        }
    }
    fn reveal(&self) {
        let hits = self.hits.borrow();
        let i = self.idx.get();
        if let Some(hit) = hits.ranges.get(i) {
            self.count.set_text(&format!(
                "{} / {}{}",
                i + 1,
                hits.ranges.len(),
                if hits.more { "+" } else { "" }
            ));
            let p = self.pages.borrow();
            let row = p.row(hit.start);
            if let Some((_, col, _)) = p.segments(p.page(row), hit).next() {
                self.jump(row, col, 0.32);
            }
        } else {
            self.count.set_text(if self.term.text().is_empty() {
                ""
            } else {
                "No match"
            });
        }
        self.highlight();
    }
    fn highlight(&self) {
        let b = self.view.buffer();
        let tag = b.tag_table().lookup("match").unwrap_or_else(|| {
            let mark = gtk::TextTag::builder()
                .name("match")
                .foreground("#031c10")
                .background("#ffe5a0")
                .build();
            b.tag_table().add(&mark);
            mark
        });
        b.remove_tag(&tag, &b.start_iter(), &b.end_iter());
        let hits = self.hits.borrow();
        if let Some(hit) = hits.ranges.get(self.idx.get()) {
            let p = self.pages.borrow();
            for (row, start, end) in p.segments(self.current.get().unwrap_or_default(), hit) {
                if let (Some(a), Some(z)) = (
                    b.iter_at_line_index(row, start),
                    b.iter_at_line_index(row, end),
                ) {
                    b.apply_tag(&tag, &a, &z);
                }
            }
        }
    }
}
