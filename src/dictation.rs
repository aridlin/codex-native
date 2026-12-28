//! Local dictation is a staging editor. Nothing here submits a turn.
mod audio;
use crate::{
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

fn button(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}

struct Panel {
    window: glib::WeakRef<gtk::Window>,
    state: gtk::Label,
    note: gtk::Label,
    record: gtk::Button,
    file: gtk::Button,
    stop: gtk::Button,
    insert: gtk::Button,
    result: gtk::TextView,
    active: RefCell<Option<Arc<audio::Job>>>,
}

impl Panel {
    fn controls(&self) {
        let active = self.active.borrow();
        let idle = active.is_none();
        self.file.set_sensitive(idle);
        self.record.set_sensitive(idle);
        self.stop.set_sensitive(
            active
                .as_ref()
                .is_some_and(|job| job.recording.load(Relaxed) && !job.stop.load(Relaxed)),
        );
        self.result.set_editable(idle);
        self.insert
            .set_sensitive(idle && self.result.buffer().char_count() > 0);
    }

    fn error(&self, msg: &str) {
        self.note.set_text(msg);
        self.note.add_css_class("error");
    }

    fn choose(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title("Transcribe local audio")
            .accept_label("Transcribe")
            .build();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        let audio = gtk::FileFilter::new();
        audio.set_name(Some("Audio recordings"));
        audio.add_mime_type("audio/*");
        for suffix in ["wav", "mp3", "ogg", "flac", "opus", "m4a", "webm"] {
            audio.add_suffix(suffix);
        }
        filters.append(&audio);
        dialog.set_filters(Some(&filters));
        let weak = Rc::downgrade(self);
        dialog.open(Some(&window), None::<&gio::Cancellable>, move |result| {
            let Some(panel) = weak.upgrade() else { return };
            match result {
                Ok(f) => match f.path() {
                    Some(path) => panel.start(Some(path)),
                    None => panel.error("Choose an audio file stored on this computer."),
                },
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled) => {}
                Err(_) => panel.error("Could not open the file chooser."),
            }
        });
    }

    fn start(self: &Rc<Self>, source: Option<PathBuf>) {
        let Some(window) = self.window.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        if self.active.borrow().is_some() {
            return;
        }
        let job = Arc::new(audio::Job::default());
        self.active.replace(Some(job.clone()));
        self.controls();
        self.note.remove_css_class("error");
        self.note
            .set_text("Processing stays on this computer. Cancel discards this session.");
        self.state.set_text(if source.is_some() {
            "TRANSCRIBING"
        } else {
            "STARTING"
        });
        let started = Instant::now();
        let weak = Rc::downgrade(self);
        let token = Arc::downgrade(&job);
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let (Some(panel), Some(task)) = (weak.upgrade(), token.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let t = started.elapsed().as_secs();
            let phase = if task.recording.load(Relaxed) {
                if task.stop.load(Relaxed) {
                    "STOPPING"
                } else {
                    "RECORDING"
                }
            } else {
                "TRANSCRIBING"
            };
            panel
                .state
                .set_text(&format!("{phase}   {:02}:{:02}", t / 60, t % 60));
            panel.controls();
            glib::ControlFlow::Continue
        });

        let weak = Rc::downgrade(self);
        let hold = window
            .transient_for()
            .and_then(|w| w.application())
            .map(|a| a.hold());
        glib::MainContext::default().spawn_local(async move {
            let _hold = hold;
            let response = gio::spawn_blocking(move || job.run(source)).await;
            let Some(panel) = weak.upgrade() else { return };
            if panel.active.take().is_none() {
                return;
            }
            match response.unwrap_or(Err("Local transcription stopped unexpectedly.")) {
                Ok(text) => {
                    let b = panel.result.buffer();
                    b.begin_user_action();
                    let mut end = b.end_iter();
                    if b.char_count() > 0 {
                        b.insert(&mut end, "\n");
                    }
                    b.insert(&mut end, &text);
                    b.place_cursor(&end);
                    b.end_user_action();
                    panel.result.scroll_mark_onscreen(&b.get_insert());
                    panel.state.set_text("REVIEW");
                    panel.note.set_text(
                        "Review or add another clip. Insert changes the draft without sending.",
                    );
                }
                Err(error) => {
                    panel.state.set_text("STOPPED");
                    panel.error(error);
                }
            }
            panel.controls();
        });
    }
}

fn position(b: &gtk::TextBuffer) -> (i32, i32) {
    (
        b.cursor_position(),
        b.iter_at_mark(&b.selection_bound()).offset(),
    )
}

pub fn open(parent: &gtk::ApplicationWindow, prompt: &gtk::TextView) {
    for existing in gtk::Window::list_toplevels() {
        if let Ok(w) = existing.downcast::<gtk::Window>()
            && w.has_css_class("dictation")
            && w.transient_for().as_ref() == Some(parent.upcast_ref())
        {
            w.present();
            return;
        }
    }
    let window = gtk::Window::builder()
        .transient_for(parent)
        .title("Local dictation")
        .modal(true)
        .destroy_with_parent(true)
        .default_width(550)
        .default_height(408)
        .build();
    window.add_css_class("dictation");
    let body = gtk::Box::new(V, 10);
    body.add_css_class("goal-editor");
    body.set_margin_start(20);
    body.set_margin_end(20);
    body.set_margin_top(16);
    body.set_margin_bottom(36);
    let heading = gtk::Box::new(H, 10);
    heading.append(&ui::label("LOCAL   /   DICTATION", "section"));
    let state = ui::short("MIC OFF");
    state.add_css_class("section");
    state.set_xalign(1.);
    heading.append(&state);
    body.append(&heading);
    let controls = gtk::Box::new(H, 8);
    let record = button("RECORD", Style::Key);
    let stop = button("STOP", Style::Danger);
    let file = button("AUDIO FILE", Style::Key);
    controls.append(&record);
    controls.append(&stop);
    let cap = ui::label("2 min max", "minor");
    cap.set_hexpand(true);
    controls.append(&cap);
    controls.append(&file);
    body.append(&controls);
    let inset = gtk::Box::new(V, 6);
    inset.set_margin_start(12);
    inset.set_margin_end(20);
    inset.set_margin_top(10);
    inset.set_margin_bottom(18);
    inset.append(&ui::label("TRANSCRIPT", "section"));
    let result = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .left_margin(8)
        .right_margin(8)
        .top_margin(6)
        .bottom_margin(6)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&result)
        .min_content_height(88)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    scroll.add_css_class("goal-text");
    inset.append(&scroll);
    let sheet = press::plate(&inset, &result, Style::Panel);
    sheet.set_vexpand(true);
    body.append(&sheet);
    let note = ui::label(
        "Whisper transcribes on this computer. Record or choose an audio file, then review the text before inserting it.",
        "goal-note",
    );
    note.set_wrap(true);
    note.set_max_width_chars(55);
    body.append(&note);

    let actions = gtk::Box::new(H, 8);
    let close = button("CANCEL", Style::Key);
    actions.append(&close);
    let fill = gtk::Box::new(H, 0);
    fill.set_hexpand(true);
    actions.append(&fill);
    let insert = button("INSERT", Style::Primary);
    actions.append(&insert);
    body.append(&actions);
    window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
    let panel = Rc::new(Panel {
        window: window.downgrade(),
        state,
        note,
        record,
        file,
        stop,
        insert,
        result,
        active: RefCell::new(None),
    });
    panel.controls();
    let weak = Rc::downgrade(&panel);
    panel.record.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            p.start(None)
        }
    });
    let weak = Rc::downgrade(&panel);
    panel.stop.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            if let Some(job) = p.active.borrow().as_ref() {
                job.stop.store(true, Relaxed);
            }
            p.stop.set_sensitive(false);
        }
    });
    let weak = Rc::downgrade(&panel);
    panel.file.connect_clicked(move |_| {
        if let Some(p) = weak.upgrade() {
            p.choose()
        }
    });
    let weak = Rc::downgrade(&panel);
    panel.result.buffer().connect_changed(move |_| {
        if let Some(p) = weak.upgrade() {
            p.controls()
        }
    });

    // A background chat switch may reuse the same view. Invalidate this
    // session even if a later switch restores identical text.
    let stale = Rc::new(Cell::new(false));
    let b = prompt.buffer();
    let start = position(&b);
    let flag = stale.clone();
    let on_edit = b.connect_changed(move |_| flag.set(true));
    let flag = stale.clone();
    let on_leave = prompt.connect_unmap(move |_| flag.set(true));
    let weak = Rc::downgrade(&panel);
    let view = prompt.downgrade();
    let disconnected = stale.clone();
    let initial = b.clone();
    panel.insert.connect_clicked(move |_| {
        let (Some(p), Some(v)) = (weak.upgrade(), view.upgrade()) else {
            return;
        };
        let Some(w) = p.window.upgrade() else { return };
        if stale.get()
            || !v.is_mapped()
            || !v.is_editable()
            || !v.is_sensitive()
            || v.root().and_downcast::<gtk::Window>() != w.transient_for()
            || v.buffer() != initial
            || position(&initial) != start
        {
            p.error("The draft changed. Copy your transcript and reopen the correct chat.");
            p.insert.set_sensitive(false);
            return;
        }
        let text = ui::content(&p.result);
        if p.active.borrow().is_some() || text.trim().is_empty() {
            return;
        }
        initial.begin_user_action();
        initial.insert_at_cursor(&text);
        initial.end_user_action();
        w.close();
        v.grab_focus();
        v.scroll_mark_onscreen(&initial.get_insert());
    });
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close()
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    let ids = Cell::new(Some((on_edit, on_leave)));
    let view = prompt.downgrade();
    window.connect_unmap(move |_| {
        disconnected.set(true);
        if let Some(job) = panel.active.take() {
            job.cancel.store(true, Relaxed);
        }
        if let Some((edit, leave)) = ids.take() {
            b.disconnect(edit);
            if let Some(v) = view.upgrade() {
                v.disconnect(leave);
            }
        }
    });
    // Avoid starting the microphone when Enter opens the action menu item.
    close.grab_focus();
    window.present();
}
