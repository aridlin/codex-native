use super::{Entry, H, Style, V, copies::Folder, escape, gio, glib, label, press};
use gtk::prelude::*;
use std::{
    cell::RefCell,
    collections::BTreeSet,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
struct Selection {
    chosen: BTreeSet<usize>,
    matches: Vec<usize>,
}

impl Selection {
    fn hidden(&self) -> usize {
        self.chosen.len()
            - self
                .matches
                .iter()
                .filter(|n| self.chosen.contains(n))
                .count()
    }
    fn include_matches(&mut self) {
        self.chosen.extend(&self.matches);
    }
}

pub(super) struct Batch {
    selection: RefCell<Selection>,
    checks: RefCell<Vec<(usize, glib::WeakRef<gtk::CheckButton>)>>,
    all: glib::WeakRef<gtk::Button>,
    all_text: gtk::Label,
    clear: glib::WeakRef<gtk::Button>,
    save: glib::WeakRef<gtk::Button>,
    save_text: gtk::Label,
    note: gtk::Label,
}

fn button(text: &str, style: Style) -> (gtk::Button, gtk::Label) {
    let b = gtk::Button::new();
    let text = label(text, "action");
    press::key(&b, &text, style);
    (b, text)
}

impl Batch {
    pub fn mount(
        window: &gtk::Window,
        body: &gtk::Box,
        snapshot: Rc<Vec<Entry>>,
        status: &gtk::Label,
    ) -> Rc<Self> {
        let bar = gtk::Box::new(H, 6);
        let (all, all_text) = button("SELECT ALL", Style::Key);
        let (clear, _) = button("CLEAR", Style::Key);
        clear.set_tooltip_text(Some("Clear selections across all pages and filters"));
        let (save, save_text) = button("SAVE…", Style::Primary);
        save.set_tooltip_text(Some(
            "Save selected files in one folder. Existing names get a number.",
        ));
        let note = label("", "minor");
        note.set_hexpand(true);
        bar.append(&all);
        bar.append(&clear);
        bar.append(&note);
        bar.append(&save);
        body.append(&bar);
        bar.set_visible(!snapshot.is_empty());
        let this = Rc::new(Self {
            selection: RefCell::default(),
            checks: RefCell::default(),
            all: all.downgrade(),
            all_text,
            clear: clear.downgrade(),
            save: save.downgrade(),
            save_text,
            note,
        });
        let owner = this.clone();
        all.connect_clicked(move |_| {
            owner.selection.borrow_mut().include_matches();
            owner.sync();
        });
        let owner = this.clone();
        clear.connect_clicked(move |_| {
            owner.selection.borrow_mut().chosen.clear();
            owner.sync();
        });
        let window = window.downgrade();
        let owner = this.clone();
        let status = status.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        if let Some(window) = window.upgrade() {
            window.connect_close_request(move |_| {
                stop.store(true, Ordering::Relaxed);
                glib::Propagation::Proceed
            });
        }
        save.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let chosen: Vec<_> = owner
                .selection
                .borrow()
                .chosen
                .iter()
                .map(|&i| (i, snapshot[i].clone()))
                .collect();
            if chosen.is_empty() {
                return;
            }
            let owner = owner.clone();
            let status = status.clone();
            let cancelled = cancelled.clone();
            glib::MainContext::default().spawn_local(async move {
                let picker = gtk::FileDialog::builder()
                    .title(format!("Save {} selected files in a folder", chosen.len()))
                    .accept_label("Save here")
                    .build();
                let folder = match picker.select_folder_future(Some(&window)).await {
                    Ok(target) => target.path(),
                    Err(e)
                        if e.matches(gtk::DialogError::Dismissed)
                            || e.matches(gtk::DialogError::Cancelled) =>
                    {
                        return;
                    }
                    Err(e) => {
                        status.set_text(&e.to_string());
                        return;
                    }
                };
                let Some(folder) = folder else {
                    status.set_text("Choose a local folder.");
                    return;
                };
                if !window.is_visible() || cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let Some(body) = window.child() else { return };
                let stop = cancelled.clone();
                status.set_text("Saving files… Close this window to cancel.");
                body.set_sensitive(false);
                let result = gio::spawn_blocking(move || export(folder, chosen, &stop)).await;
                body.set_sensitive(true);
                if !window.is_visible() || cancelled.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(Ok(report)) => {
                        owner.selection.borrow_mut().chosen = report.failed;
                        owner.sync();
                        status.set_text(&report.summary);
                        show_report(&window, &report.summary, &report.details);
                    }
                    Ok(Err(err)) => status.set_text(&err),
                    Err(_) => status.set_text("Could not finish saving. Check the destination."),
                }
            });
        });
        this
    }

    pub fn filter(&self, matches: Vec<usize>) {
        self.checks.borrow_mut().clear();
        self.selection.borrow_mut().matches = matches;
        self.update();
    }

    pub fn check(self: &Rc<Self>, i: usize, name: &str) -> gtk::CheckButton {
        let check = gtk::CheckButton::new();
        check.set_active(self.selection.borrow().chosen.contains(&i));
        check.set_tooltip_text(Some(&format!("Select {name}")));
        check.update_property(&[gtk::accessible::Property::Label(&format!("Select {name}"))]);
        let owner = self.clone();
        check.connect_toggled(move |b| {
            let changed = if b.is_active() {
                owner.selection.borrow_mut().chosen.insert(i)
            } else {
                owner.selection.borrow_mut().chosen.remove(&i)
            };
            if changed {
                owner.update();
            }
        });
        self.checks.borrow_mut().push((i, check.downgrade()));
        check
    }

    fn sync(&self) {
        for (i, b) in self.checks.borrow().iter() {
            if let Some(check) = b.upgrade() {
                let active = self.selection.borrow().chosen.contains(i);
                check.set_active(active);
            }
        }
        self.update();
    }

    fn update(&self) {
        let s = self.selection.borrow();
        let n = s.chosen.len();
        let hidden = s.hidden();
        self.note.set_text(&match (n, hidden) {
            (0, _) => "Choose files to save".into(),
            (_, 0) => format!("{n} selected"),
            _ => format!("{n} selected · {hidden} hidden"),
        });
        self.save_text.set_text(&if n == 0 {
            "SAVE…".into()
        } else {
            format!("SAVE {n}…")
        });
        self.all_text
            .set_text(&format!("SELECT {}", s.matches.len()));
        if let Some(b) = self.all.upgrade() {
            b.set_sensitive(n - hidden < s.matches.len());
            b.set_tooltip_text(Some("Select all matching files across every page"));
        }
        if let Some(b) = self.clear.upgrade() {
            b.set_sensitive(n > 0);
        }
        if let Some(b) = self.save.upgrade() {
            b.set_sensitive(n > 0);
        }
    }
}

struct Report {
    failed: BTreeSet<usize>,
    summary: String,
    details: String,
}

fn export(
    folder: PathBuf,
    chosen: Vec<(usize, Entry)>,
    cancel: &AtomicBool,
) -> Result<Report, String> {
    let dest = Folder::open(&folder)?;
    let total = chosen.len();
    let mut failed = BTreeSet::new();
    let mut errors = Vec::new();
    let mut saved = Vec::new();
    for (i, e) in chosen {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        match dest.save(&e.source, &e.name, true, cancel) {
            Ok(name) => saved.push(if name == e.name {
                name
            } else {
                format!("{}  →  {name}", e.name)
            }),
            Err(err) => {
                failed.insert(i);
                errors.push(format!("{}  ·  {err}", e.name));
            }
        }
    }
    let mut summary = format!("Saved {} of {total} files", saved.len());
    let mut details = String::new();
    if !errors.is_empty() {
        summary.push_str(" · Failed files remain selected");
        details.push_str(&format!("UNSAVED\n{}\n\n", errors.join("\n")));
    }
    details.push_str(&format!("DESTINATION\n{}", folder.to_string_lossy()));
    if !saved.is_empty() {
        details.push_str(&format!("\n\nSAVED\n{}", saved.join("\n")));
    }
    Ok(Report {
        failed,
        summary,
        details,
    })
}

fn show_report(parent: &gtk::Window, title: &str, text: &str) {
    let window = gtk::Window::builder()
        .title("Save results")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(550)
        .default_height(340)
        .build();
    let body = gtk::Box::new(V, 10);
    body.add_css_class("chat-files");
    let title = label(title, "section");
    title.set_wrap(true);
    body.append(&title);
    let list = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(10)
        .right_margin(12)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    list.buffer().set_text(text);
    let view = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    view.add_css_class("goal-editor");
    let pane = press::plate(&view, &list, Style::Panel);
    pane.set_vexpand(true);
    body.append(&pane);
    let (done, _) = button("DONE", Style::Primary);
    done.set_halign(gtk::Align::End);
    let weak = window.downgrade();
    done.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close()
        }
    });
    body.append(&done);
    window.set_child(Some(&body));
    escape(&window);
    window.present();
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    #[test]
    fn selections_span_pages_and_filters_without_duplicates() {
        let mut s = Selection {
            matches: (0..74).collect(),
            ..Selection::default()
        };
        s.include_matches();
        s.matches = vec![73, 74];
        assert_eq!(s.hidden(), 73);
        s.include_matches();
        assert_eq!(s.chosen.len(), 75);
        assert_eq!(s.hidden(), 73);
    }

    #[test]
    fn a_missing_source_does_not_prevent_later_saves_or_clobber_existing_files() {
        let folder = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        std::fs::create_dir(&folder).unwrap();
        let entry = |source| Entry {
            source,
            name: "map.png".into(),
            mine: false,
            caption: String::new(),
        };
        std::fs::write(folder.join("map.png"), b"before").unwrap();
        let choices = vec![
            (0, entry(Source::Embedded(b"first".as_slice().into()))),
            (1, entry(Source::Local(folder.join("missing")))),
            (2, entry(Source::Embedded(b"last".as_slice().into()))),
        ];
        let report = export(folder.clone(), choices, &AtomicBool::new(false)).unwrap();
        assert_eq!(report.failed, BTreeSet::from([1]));
        assert_eq!(std::fs::read(folder.join("map.png")).unwrap(), b"before");
        assert_eq!(std::fs::read(folder.join("map (2).png")).unwrap(), b"first");
        assert_eq!(std::fs::read(folder.join("map (3).png")).unwrap(), b"last");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
