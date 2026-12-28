//! Codex exports read saved turns. ChatGPT exports use only text already in
//! this session. Neither read sends a receipt, navigates or writes a file.
mod markdown;
mod pdf;
use crate::{
    Client, Event, Phase, Request as Rpc, emit, icons,
    press::{self, Style},
    server, ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use markdown::Document;
use serde_json::Value;

#[derive(Default)]
pub struct State(Option<Export>);

pub enum Action {
    Close(u64),
    Render(u64),
    Timeout(u64),
}
pub struct Request(u64);
struct Export {
    id: u64,
    // Only the Codex branch holds a thread id usable in an RPC.
    thread: Option<String>,
    reading: Option<u64>,
    doc: Document,
    window: gtk::Window,
    tools: gtk::CheckButton,
    preview: gtk::TextView,
    status: gtk::Label,
    buttons: gtk::Box,
}

impl State {
    pub fn reset(&mut self) {
        if let Some(session) = self.0.take() {
            session.window.close()
        }
    }
}

fn button(label: &str, style: Style) -> gtk::Button {
    let b = gtk::Button::new();
    press::key(&b, &ui::label(label, "action"), style);
    b
}

fn markdown(view: &gtk::TextView) -> String {
    let b = view.buffer();
    let (a, z) = b.bounds();
    b.text(&a, &z, true).into()
}

#[derive(Clone, Copy)]
enum Format {
    Markdown,
    Pdf,
}

impl Format {
    async fn save(
        self,
        window: &gtk::Window,
        preview: &gtk::TextView,
        label: &gtk::Label,
        web: bool,
    ) -> Result<String, &'static str> {
        let name = if web { "chatgpt-chat" } else { "codex-chat" };
        let (title, ext) = match self {
            Self::Markdown => ("Save Markdown", "md"),
            Self::Pdf => ("Save PDF", "pdf"),
        };
        let dialog = gtk::FileDialog::builder()
            .title(title)
            .initial_name(format!("{name}.{ext}"))
            .build();
        let target = match dialog.save_future(Some(window)).await {
            Ok(file) if file.is_native() && file.path().is_some() => file,
            Ok(_) => return Err("Choose a local file."),
            Err(e)
                if e.matches(gtk::DialogError::Dismissed)
                    || e.matches(gtk::DialogError::Cancelled) =>
            {
                return Ok("Save cancelled".into());
            }
            Err(_) => return Err("Could not open the file chooser."),
        };
        // Disconnecting or changing accounts closes the preview. Check after
        // both the system chooser and a potentially lengthy PDF render.
        if !window.is_visible() {
            return Ok("Save cancelled".into());
        }
        let text = markdown(preview);
        let (bytes, message) = match self {
            Self::Markdown => (text.into_bytes(), "Markdown saved".into()),
            Self::Pdf => {
                label.set_text("Preparing PDF…");
                let (bytes, pages) = pdf::render(window, text).await?;
                let noun = if pages == 1 { "page" } else { "pages" };
                (bytes, format!("PDF saved  ·  {pages} {noun}"))
            }
        };
        if !window.is_visible() {
            return Ok("Save cancelled".into());
        }
        let flags = gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION;
        target
            .replace_contents_future(bytes, None, false, flags)
            .await
            .map(|_| message)
            .map_err(|_| "Could not save this file.")
    }
}

impl Export {
    fn new(c: &mut Client, thread: Option<String>) -> Self {
        // Opening a local preview has no request to advance the serial.
        // A delayed Close for a previous preview must not close this one.
        c.serial += 1;
        let id = c.serial;
        let web = thread.is_none();
        let window = gtk::Window::builder()
            .title(if web {
                "Export ChatGPT chat"
            } else {
                "Export Codex chat"
            })
            .transient_for(&c.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(650)
            .default_height(478)
            .build();
        let body = gtk::Box::new(V, 9);
        body.add_css_class("goal-editor");
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(12);
        body.set_margin_bottom(32);
        let head = gtk::Box::new(H, 12);
        head.append(&ui::label(
            if web {
                "CHATGPT   /   EXPORT"
            } else {
                "CODEX   /   EXPORT"
            },
            "section",
        ));
        let title = ui::short(&c.ui.title.text());
        title.add_css_class("title");
        head.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        head.append(&close);
        body.append(&head);
        let help = ui::label(
            if web {
                "Local text only. Drafts, images and file attachments stay out of the export."
            } else {
                "Saved messages only. Drafts and attached files stay out of the export."
            },
            "minor",
        );
        help.set_wrap(true);
        help.set_max_width_chars(55);
        body.append(&help);
        let preview = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(6)
            .right_margin(8)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&preview)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .margin_start(10)
            .margin_end(20)
            .margin_top(10)
            .margin_bottom(14)
            .build();
        let plate = press::plate(&scroll, &preview, Style::Panel);
        plate.set_vexpand(true);
        body.append(&plate);
        let tools =
            gtk::CheckButton::with_label("Include tool summaries, file paths, commands and output");
        tools.set_sensitive(false);
        tools.set_visible(!web);
        let tx = c.active.tx.for_page(0);
        tools.connect_toggled(move |_| emit(&tx, Event::Export(Action::Render(id))));
        body.append(&tools);
        let note = ui::label(
            "Review the text for private details before sharing.",
            "goal-note",
        );
        body.append(&note);
        let bottom = gtk::Box::new(H, 8);
        let status = ui::short("Reading saved messages…");
        status.add_css_class("goal-note");
        bottom.append(&status);
        let buttons = gtk::Box::new(H, 8);
        let copy = button("COPY", Style::Key);
        let pdf = button("SAVE PDF", Style::Key);
        pdf.set_tooltip_text(Some("Save the preview as searchable A4 pages"));
        let save = button("SAVE MD", Style::Primary);
        save.set_tooltip_text(Some("Save as Markdown"));
        buttons.append(&pdf);
        buttons.append(&copy);
        buttons.append(&save);
        buttons.set_sensitive(false);
        bottom.append(&buttons);
        body.append(&bottom);
        let (reader, label) = (preview.clone(), status.clone());
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&markdown(&reader));
            label.set_text("Copied Markdown");
            label.set_tooltip_text(None);
        });
        for (button, format) in [(save, Format::Markdown), (pdf, Format::Pdf)] {
            let (weak, reader, label, controls, option) = (
                window.downgrade(),
                preview.clone(),
                status.clone(),
                buttons.downgrade(),
                tools.clone(),
            );
            button.connect_clicked(move |_| {
                let (Some(w), Some(controls)) = (weak.upgrade(), controls.upgrade()) else {
                    return;
                };
                controls.set_sensitive(false);
                let enabled = option.is_sensitive();
                option.set_sensitive(false);
                let (reader, label, option) = (reader.clone(), label.clone(), option.clone());
                glib::MainContext::default().spawn_local(async move {
                    let text = format
                        .save(&w, &reader, &label, web)
                        .await
                        .unwrap_or_else(String::from);
                    label.set_text(&text);
                    label.set_tooltip_text(Some(&text));
                    controls.set_sensitive(true);
                    option.set_sensitive(enabled);
                });
            });
        }
        window.set_child(Some(&press::plate(&body, &body, Style::Paper)));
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
        let tx = c.active.tx.for_page(0);
        window.connect_close_request(move |_| {
            emit(&tx, Event::Export(Action::Close(id)));
            glib::Propagation::Proceed
        });
        window.present();
        Self {
            id,
            thread,
            reading: None,
            doc: Document::default(),
            window,
            tools,
            preview,
            status,
            buttons,
        }
    }
    fn present_text(&self, text: &str, description: &str) {
        let b = self.preview.buffer();
        b.set_text(text);
        b.place_cursor(&b.start_iter());
        self.preview.scroll_mark_onscreen(&b.get_insert());
        self.status.set_tooltip_text(None);
        self.status.set_text(&format!(
            "{description}  ·  {} bytes",
            crate::status::number(text.len() as u64)
        ));
        self.buttons.set_sensitive(true);
    }
    fn render(&self) {
        let noun = if self.doc.turns() == 1 {
            "turn"
        } else {
            "turns"
        };
        self.present_text(
            &self.doc.render(self.tools.is_active()),
            &format!("{} saved {noun}", self.doc.turns()),
        );
    }
    fn error(&mut self, reason: &str) {
        self.reading = None;
        self.doc = Document::default();
        self.preview.buffer().set_text(reason);
        self.status.set_text("Export unavailable");
        self.status.add_css_class("error");
    }
}
impl Client {
    pub fn open_export(&mut self) {
        if !self.foreground {
            return;
        }
        if self.web.active {
            if self.web.busy || self.web.pending.is_some() {
                self.ui.message(
                    "Wait until ChatGPT finishes loading or replying to export.",
                    false,
                );
                return;
            }
            let Some(id) = self.web.id.as_deref() else {
                self.ui
                    .message("Open a ChatGPT conversation to export its messages.", false);
                return;
            };
            let result = markdown::chatgpt(&self.inbox, id);
            self.export.reset();
            let mut s = Export::new(self, None);
            match result {
                Ok((text, count)) => {
                    let noun = if count == 1 { "message" } else { "messages" };
                    s.present_text(&text, &format!("{count} {noun}"));
                }
                Err(reason) => s.error(reason),
            }
            self.export.0 = Some(s);
            return;
        }
        let Some(thread) = self.active.id.clone() else {
            self.ui
                .message("Open a saved Codex chat to export it.", false);
            return;
        };
        if !self.ready || self.active.phase != Phase::Idle {
            self.ui.message(
                "Reconnect or wait until the task finishes to export.",
                false,
            );
            return;
        }
        self.export.reset();
        self.export.0 = Some(Export::new(self, Some(thread)));
        self.read_export(Value::Null);
    }

    fn read_export(&mut self, cursor: Value) {
        let Some(s) = self.export.0.as_mut() else {
            return;
        };
        let seq = self.serial + 1;
        let Some(thread) = &s.thread else {
            return;
        };
        let args = server::history(thread, &cursor);
        s.reading = Some(seq);
        self.request(Rpc::Export(Request(seq)), "thread/turns/list", args);
        let tx = self.active.tx.for_page(0);
        glib::timeout_add_seconds_local_once(30, move || {
            emit(&tx, Event::Export(Action::Timeout(seq)))
        });
    }

    pub fn export_reply(&mut self, Request(seq): Request, v: &Value) {
        let Some(s) = self
            .export
            .0
            .as_mut()
            .filter(|s| s.reading == Some(seq) && s.window.is_visible())
        else {
            return;
        };
        s.reading = None;
        match s.doc.page(v) {
            Err(e) => s.error(e),
            Ok(Some(cursor)) => {
                s.status
                    .set_text(&format!("Reading history  ·  {} turns", s.doc.turns()));
                self.read_export(Value::String(cursor));
            }
            Ok(None) => {
                s.tools.set_sensitive(s.doc.tools());
                if s.doc.tool_limit() {
                    s.tools
                        .set_label(Some("Tool details exceed 8 MiB and were omitted."));
                }
                s.render();
            }
        }
    }

    pub fn export_action(&mut self, a: Action) {
        let Some(s) = self.export.0.as_mut() else {
            return;
        };
        match a {
            Action::Close(id) if s.id == id => {
                if let Some(seq) = s.reading {
                    self.pending.remove(&seq);
                }
                self.export.0 = None;
            }
            Action::Render(id) if s.id == id && s.thread.is_some() && s.buttons.is_sensitive() => {
                s.render()
            }
            Action::Timeout(seq) if s.reading == Some(seq) => {
                self.pending.remove(&seq);
                s.error("Reading history timed out. Close and try again.");
            }
            _ => {}
        }
    }
}
