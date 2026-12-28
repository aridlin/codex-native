use super::{Action, Event, Sender, emit, vte::Screen};
use crate::{
    icons,
    press::{self, Style},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib,
    prelude::*,
};
use std::{cell::Cell, rc::Rc};

pub struct Panel {
    pub window: gtk::Window,
    pub screen: Screen,
    pub detail: gtk::Label,
    pub folder: gtk::Label,
    run: gtk::Button,
    stop: gtk::Button,
    paste: gtk::Button,
    active: Rc<Cell<bool>>,
}
fn key(title: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(title, "action"), style);
    b
}
impl Panel {
    pub fn new(
        parent: &gtk::ApplicationWindow,
        tx: &Sender,
        token: u64,
        write: bool,
    ) -> Option<Self> {
        let screen = Screen::new(tx, token)?;
        let window = gtk::Window::builder()
            .title("Workspace terminal")
            .transient_for(parent)
            .destroy_with_parent(true)
            .default_width(730)
            .default_height(450)
            .build();
        let body = gtk::Box::new(V, 8);
        body.set_margin_start(17);
        body.set_margin_end(17);
        body.set_margin_top(11);
        body.set_margin_bottom(28);
        let head = gtk::Box::new(H, 8);
        head.append(&ui::label("TERMINAL   /", "section"));
        let folder = ui::short("");
        head.append(&folder);
        head.append(&ui::label(
            if write {
                "WORKSPACE WRITE"
            } else {
                "READ ONLY"
            },
            "section",
        ));
        let hide = gtk::Button::with_label("Hide");
        hide.set_tooltip_text(Some("Keep this shell running  ·  Ctrl `"));
        let weak = window.downgrade();
        hide.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.set_visible(false);
            }
        });
        head.append(&hide);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close terminal"));
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);
        let box_ = gtk::Box::new(H, 4);
        box_.set_margin_start(12);
        box_.set_margin_top(10);
        box_.set_margin_end(16);
        box_.set_margin_bottom(14);
        box_.append(screen.widget());
        if let Ok(scrollable) = screen.widget().clone().dynamic_cast::<gtk::Scrollable>() {
            box_.append(&gtk::Scrollbar::new(V, scrollable.vadjustment().as_ref()));
        }
        let plate = press::plate(&box_, screen.widget(), Style::Panel);
        plate.set_vexpand(true);
        body.append(&plate);
        let foot = gtk::Box::new(H, 6);
        foot.add_css_class("section-notice");
        let detail = ui::short("Bash  ·  Network off  ·  No messages sent");
        detail.add_css_class("minor");
        detail.set_margin_start(6);
        foot.append(&detail);
        let copy = gtk::Button::with_label("Copy");
        copy.set_tooltip_text(Some("Copy selection  ·  Ctrl Shift C"));
        let paste = gtk::Button::with_label("Paste");
        paste.set_tooltip_text(Some("Paste into shell  ·  Ctrl Shift V"));
        paste.set_sensitive(false);
        let run = key("Start", Style::Primary);
        let stop = key("Stop", Style::Danger);
        stop.set_visible(false);
        for (button, action) in [
            (&copy, Action::Copy(token)),
            (&paste, Action::Paste(token)),
            (&run, Action::Start(token)),
            (&stop, Action::Confirm(token, false)),
        ] {
            let tx = tx.clone();
            button.connect_clicked(move |_| emit(&tx, Event::Console(action.clone())));
            foot.append(button);
        }
        body.append(&foot);
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let active = Rc::new(Cell::new(false));
        let busy = active.clone();
        let send = tx.clone();
        window.connect_close_request(move |_| {
            if busy.get() {
                emit(&send, Event::Console(Action::Confirm(token, true)));
                glib::Propagation::Stop
            } else {
                emit(&send, Event::Console(Action::Closed(token)));
                glib::Propagation::Proceed
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = window.downgrade();
        let busy = active.clone();
        let send = tx.clone();
        keys.connect_key_pressed(move |_, k, _, mods| {
            let Some(win) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let cs = ctrl && mods.contains(gdk::ModifierType::SHIFT_MASK);
            match k {
                gdk::Key::grave if ctrl => win.set_visible(false),
                gdk::Key::Escape if !busy.get() => win.close(),
                gdk::Key::C if cs => emit(&send, Event::Console(Action::Copy(token))),
                gdk::Key::V if cs => emit(&send, Event::Console(Action::Paste(token))),
                gdk::Key::Return | gdk::Key::KP_Enter
                    if !busy.get()
                        && !ctrl
                        && GtkWindowExt::focus(&win) == win.default_widget() =>
                {
                    emit(&send, Event::Console(Action::Start(token)))
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        window.set_default_widget(Some(&run));
        let send = tx.clone();
        window.connect_realize(move |w| {
            if let Some(surface) = w.surface() {
                let send = send.clone();
                surface.connect_layout(move |_, _, _| {
                    emit(&send, Event::Console(Action::Layout(token)))
                });
            }
        });
        Some(Self {
            window,
            screen,
            detail,
            folder,
            run,
            stop,
            paste,
            active,
        })
    }
    pub fn cwd(&self, path: &str) {
        self.folder.set_text(if path.is_empty() {
            "New chat · folder created on Start"
        } else {
            std::path::Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
        });
        self.folder
            .set_tooltip_text((!path.is_empty()).then_some(path));
    }
    pub fn show(&self) {
        self.window.present();
        if self.active.get() {
            self.screen.widget().grab_focus();
        } else {
            self.run.grab_focus();
        }
    }
    pub fn status(&self, s: &str) {
        self.detail.set_text(s);
        self.detail.set_tooltip_text(Some(s));
    }
    pub fn running(&self, running: bool) {
        self.active.set(running);
        self.run.set_visible(!running);
        self.stop.set_visible(running);
        self.paste.set_sensitive(running);
        self.screen.enable(running);
        if !running {
            self.run.grab_focus();
        }
    }
    pub fn destroy(&self) {
        self.active.set(false);
        self.window.destroy();
    }
}
