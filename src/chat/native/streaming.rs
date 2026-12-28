//! An append-only plan reply needs just one outstanding wake-up per batch.
//! The network worker never sends a full copy of the preceding answer.
use super::*;
use crate::{
    press::{self, Style},
    ui,
};
use std::sync::Mutex;

#[derive(Clone, Default)]
pub(super) struct Pending(Arc<Mutex<String>>);
impl Pending {
    fn push(&self, delta: &str) -> bool {
        let mut pending = self.0.lock().unwrap();
        let wake = pending.is_empty() && !delta.is_empty();
        pending.push_str(delta);
        wake
    }
    fn take(&self) -> String {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
    pub(super) fn receive(&self, tx: &Sender, epoch: u64, n: u64, delta: &str) -> bool {
        if self.push(delta) {
            deliver(tx, Reply::Append(epoch, n))
        }
        !tx.is_closed()
    }
}
impl Stream {
    fn append(&mut self) -> Option<(&str, String)> {
        let text = self.pending.as_ref()?.take();
        if text.is_empty() {
            return None;
        }
        let msg = self.messages.first_mut()?;
        msg.text.push_str(&text);
        Some((&msg.id, text))
    }
}
pub struct Partial {
    text: String,
    stopped: bool,
    window: glib::WeakRef<gtk::Window>,
}
impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(window) = self.window.upgrade() {
            window.close()
        }
    }
}
impl Client {
    pub(super) fn append_plan(&mut self) {
        if let Some(stream) = &mut self.web.streaming
            && let Some((id, text)) = stream.append()
        {
            self.active.log.delta(id, &text);
        }
    }
    pub(super) fn finish_plan(&mut self, n: u64, result: Result<String, Error>) {
        let Some(stream) = self.web.streaming.as_mut() else {
            return;
        };
        stream.append();
        let completed = result.map(|id| (id, std::mem::take(&mut stream.messages)));
        self.native_done(n, completed);
    }
    pub(super) fn keep_partial(&mut self, stopped: bool) {
        if !self.native.using_plan() {
            return;
        }
        let Some(stream) = &mut self.web.streaming else {
            return;
        };
        stream.active.store(false, Ordering::Release);
        stream.append();
        if let Some(msg) = stream.messages.first_mut()
            && !msg.text.is_empty()
        {
            self.web.partial = Some(Partial {
                text: std::mem::take(&mut msg.text).replace('\0', "�"),
                stopped,
                window: glib::WeakRef::new(),
            });
        }
    }
    pub fn show_partial(&self) {
        let Some(part) = self.web.partial.as_ref() else {
            return;
        };
        if !self.web.active || !self.native.using_plan() || self.web.streaming.is_some() {
            return;
        }
        if let Some(win) = part.window.upgrade() {
            win.present();
            return;
        }
        let win = gtk::Window::builder()
            .title("Partial reply")
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(550)
            .default_height(344)
            .build();
        part.window.set(Some(&win));
        win.add_css_class("chat-management-dialog");
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.append(&ui::label(
            if part.stopped {
                "CHATGPT    /    STOPPED"
            } else {
                "CHATGPT    /    INTERRUPTED"
            },
            "section",
        ));
        let note = ui::label(
            "This reply is incomplete. Copy what you need before leaving this chat or sending again. It stays out of chat history.",
            "minor",
        );
        note.set_wrap(true);
        note.set_max_width_chars(55);
        body.append(&note);
        let text = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(10)
            .right_margin(10)
            .top_margin(10)
            .bottom_margin(10)
            .build();
        text.add_css_class("transcript");
        text.buffer().set_text(&part.text);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .vexpand(true)
            .min_content_height(80)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let panel = press::plate(&scroll, &scroll, Style::Panel);
        panel.set_vexpand(true);
        body.append(&panel);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let button = |name: &str, style: Style| {
            let b = gtk::Button::new();
            press::key(&b, &ui::label(name, "action"), style);
            actions.append(&b);
            b
        };
        let discard = button("Discard", Style::Danger);
        let tx = self.active.tx.clone();
        let serial = self.web.serial;
        let weak = win.downgrade();
        discard.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close()
            }
            emit(&tx, Event::Chat(Input::DiscardPartial(serial)))
        });
        let close = button("Close", Style::Key);
        let weak = win.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        let copy = gtk::Button::new();
        let caption = ui::label("Copy reply", "action");
        press::key(&copy, &caption, Style::Primary);
        actions.append(&copy);
        copy.set_hexpand(true);
        let buffer = text.buffer();
        copy.connect_clicked(move |b| {
            let (start, end) = buffer.bounds();
            b.clipboard().set_text(&buffer.text(&start, &end, false));
            caption.set_text("Copied");
        });
        body.append(&actions);
        let keys = gtk::EventControllerKey::new();
        let weak = win.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(keys);
        win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        close.grab_focus();
        win.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_wakeup_for_unread_fragments() {
        let buf = Pending::default();
        assert!(!buf.push(""));
        assert!(buf.push("🦀"));
        for _ in 0..50000 {
            assert!(!buf.push("ź"))
        }
        assert_eq!(buf.take(), format!("🦀{}", "ź".repeat(50000)));
        assert!(buf.take().is_empty());
        assert!(buf.push("last"));
        assert_eq!(buf.take(), "last");
    }
}
