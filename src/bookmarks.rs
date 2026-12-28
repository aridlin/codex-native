//! Local links to saved Codex replies. A shared, window-scoped index lets
//! hidden tasks and older pages paint their icons without reading the disk.
mod panel;
mod store;

use crate::{Client, Event, Sender, emit, icons, remote};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub thread: String,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    key: Key,
    name: String,
}

#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    rows: Vec<Mark>,
    buttons: Vec<(Key, glib::WeakRef<gtk::Button>)>,
    window: glib::WeakRef<gtk::Window>,
}
#[derive(Clone, Default)]
pub struct Index(Rc<RefCell<State>>);

fn paint(button: &gtk::Button, mark: Option<&Mark>) {
    let on = mark.is_some();
    if button.child().is_none() || button.has_css_class("bookmarked") != on {
        if on {
            button.add_css_class("bookmarked")
        } else {
            button.remove_css_class("bookmarked")
        }
        button.set_child(Some(&icons::icon(if on {
            "bookmark-filled"
        } else {
            "bookmark"
        })));
    }
    let text = mark.map_or_else(
        || "Bookmark reply  ·  F9 to view all".into(),
        |m| format!("Edit bookmark  ·  {}", m.name),
    );
    button.set_tooltip_text(Some(&text));
    button.update_property(&[gtk::accessible::Property::Label(&text)]);
}

impl State {
    fn replace(&mut self, rows: Vec<Mark>) {
        self.rows = rows;
        self.buttons.retain(|(key, weak)| {
            let Some(b) = weak.upgrade() else {
                return false;
            };
            paint(&b, self.rows.iter().find(|m| &m.key == key));
            true
        });
    }
}
impl Index {
    pub fn reset(&self) {
        let s = self.0.take();
        if let Some(window) = s.window.upgrade() {
            window.close()
        }
    }
    pub fn account(&self, identity: &serde_json::Value) {
        let path = remote::account_key(identity).map(|key| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| glib::home_dir().join(".local/state"))
                .join("codex-native/bookmarks")
                .join(format!("{key}.json"))
        });
        if self.0.borrow().path != path {
            self.reset();
            self.0.borrow_mut().path = path;
            // Keep startup unobtrusive. Report read errors on first use.
            let _ = self.reload();
        }
    }
    fn reload(&self) -> store::Result<()> {
        let mut state = self.0.borrow_mut();
        if let Some(path) = state.path.as_deref() {
            let rows = store::load(path)?;
            state.replace(rows);
        }
        Ok(())
    }
    pub fn button(
        &self,
        tx: &Sender,
        thread: &str,
        message: String,
        raw: &str,
    ) -> Option<gtk::Button> {
        let key = Key {
            thread: thread.into(),
            message,
        };
        if !key.valid() {
            return None;
        }
        let mut s = self.0.borrow_mut();
        let b = gtk::Button::new();
        b.add_css_class("code-action");
        paint(&b, s.rows.iter().find(|m| m.key == key));
        if s.buttons.len().is_multiple_of(64) {
            s.buttons.retain(|(_, b)| b.upgrade().is_some());
        }
        s.buttons.push((key.clone(), b.downgrade()));
        let tx = tx.clone();
        let line = raw
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("Codex reply");
        let name = line
            .trim_start_matches('#')
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(96)
            .collect();
        let m = Mark { key, name };
        b.connect_clicked(move |_| emit(&tx, Event::Bookmarks(Some(m.clone()))));
        Some(b)
    }
}
impl Client {
    pub fn bookmark_panel(&self, edit: Option<Mark>) {
        if !self.foreground
            || edit
                .as_ref()
                .is_some_and(|m| self.web.active || self.active.id.as_ref() != Some(&m.key.thread))
        {
            return;
        }
        let index = &self.bookmarks;
        if let Some(w) = index.0.borrow().window.upgrade() {
            w.present();
            return;
        }
        if let Err(e) = index.reload() {
            return self.ui.message(e, true);
        }
        let tx = self.active.tx.clone();
        let login = self.login;
        let mut titles: std::collections::HashMap<String, String> = self
            .chats
            .iter()
            .filter(|v| !crate::inbox::web(v))
            .filter_map(|v| Some((v["id"].as_str()?.into(), crate::transcript::title(v))))
            .collect();
        if let Some(thread) = &self.active.id
            && !self.web.active
        {
            titles.insert(thread.clone(), format!("Here  ·  {}", self.ui.title.text()));
        }
        let window = panel::open(&self.ui.window, index.clone(), edit, titles, move |key| {
            emit(&tx, Event::OpenBookmark(login, key))
        });
        index.0.borrow().window.set(Some(&window));
    }
}
