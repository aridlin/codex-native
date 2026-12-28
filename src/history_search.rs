//! Server-side message search. Queries and snippets live only in this dialog.
//! The regular sidebar continues to filter titles and includes ChatGPT.
use crate::{
    Client, Event, Request, Sender, emit, icons, inbox,
    press::{self, Style},
    transcript::{string, title},
    ui,
};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, glib, pango,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SIZE: usize = 15;
const HINT: &str = "Search messages in recent and older Codex chats. Archived chats are excluded.";

#[derive(Default)]
struct Pages {
    cursors: Vec<String>,
    next: Option<String>,
}

impl Pages {
    fn params(&self, query: &str) -> Value {
        json!({"searchTerm":query.trim(),"currentAccountOnly":true,"archived":false,
          "sortKey":"updated_at","limit":SIZE,"cursor":self.cursors.last()})
    }
    fn move_by(&mut self, forward: bool) -> bool {
        if forward {
            let Some(cursor) = self.next.take() else {
                return false;
            };
            self.cursors.push(cursor);
        } else if self.cursors.pop().is_none() {
            return false;
        }
        self.next = None;
        true
    }
    fn received(&mut self, value: &Value) {
        self.next = value["nextCursor"]
            .as_str()
            .filter(|s| !s.is_empty() && !self.cursors.iter().any(|c| c == s))
            .map(str::to_owned);
    }
}

fn clean(s: &str) -> String {
    s.chars()
        .take(2400)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn highlight(text: &str, term: &str) -> (String, Option<(u32, u32)>) {
    let source = glib::GString::from(clean(text));
    let found = glib::Regex::new(
        &glib::Regex::escape_string(term),
        glib::RegexCompileFlags::CASELESS,
        glib::RegexMatchFlags::empty(),
    )
    .ok()
    .flatten()
    .and_then(|r| {
        r.match_(source.as_gstr(), glib::RegexMatchFlags::empty())
            .ok()?
            .fetch_pos(0)
    });
    let Some((a, b)) = found else {
        return (source.into(), None);
    };
    let start = a as usize;
    let offset = source[..start]
        .char_indices()
        .rev()
        .nth(42)
        .map_or(0, |(i, _)| i);
    let prefix = if offset > 0 { "…" } else { "" };
    let snippet = format!("{prefix}{}", &source[offset..]);
    let begin = start - offset + prefix.len();
    (snippet, Some((begin as u32, begin as u32 + (b - a) as u32)))
}

fn row(result: &Value, term: &str) -> Option<gtk::ListBoxRow> {
    let thread = &result["thread"];
    let id = string(&thread["id"]);
    if !inbox::valid_id(id) || thread["archived"] == true {
        return None;
    }
    let line = gtk::Box::new(H, 8);
    let heading = ui::short(&clean(&title(thread)));
    heading.add_css_class("history-title");
    line.append(&icons::icon("product-codex"));
    line.append(&heading);
    let stamp = inbox::when(thread);
    if stamp > 0
        && let Ok(t) = glib::DateTime::from_unix_local(stamp)
        && let Ok(s) = t.format("%d %b %Y")
    {
        line.append(&ui::label(&s, "minor"));
    }
    let body = gtk::Box::new(V, 3);
    body.append(&line);
    let (snippet, span) = highlight(string(&result["snippet"]), term);
    let detail = ui::short(&snippet);
    detail.set_wrap(true);
    detail.set_wrap_mode(pango::WrapMode::WordChar);
    detail.set_lines(2);
    detail.set_margin_start(24);
    if let Some((first, last)) = span {
        let attrs = pango::AttrList::new();
        for mut color in [
            pango::AttrColor::new_background(0x8686, 0xeeee, 0x7676),
            pango::AttrColor::new_foreground(0x0303, 0x1c1c, 0x1010),
        ] {
            color.set_start_index(first);
            color.set_end_index(last);
            attrs.insert(color);
        }
        detail.set_attributes(Some(&attrs));
    }
    body.append(&detail);
    let row = gtk::ListBoxRow::new();
    row.set_widget_name(id);
    row.set_child(Some(&body));
    Some(row)
}

struct State {
    tx: Sender,
    dialog: gtk::Window,
    field: gtk::Entry,
    find: gtk::Button,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    status: gtk::Label,
    empty: gtk::Label,
    previous: gtk::Button,
    next: gtk::Button,
    pages: RefCell<Pages>,
    queued: Cell<bool>,
    pending: Cell<Option<u64>>,
    cancel: Cell<Option<u64>>,
}

impl State {
    fn clear(&self) {
        while let Some(w) = self.list.row_at_index(0) {
            self.list.remove(&w);
        }
        self.scroll.vadjustment().set_value(0.);
    }
    fn busy(&self) -> bool {
        self.queued.get() || self.pending.get().is_some()
    }
    fn sync(&self, text: &str) {
        if self.list.row_at_index(0).is_none() {
            self.empty.set_text(text);
            self.status.set_text("Enter to search    ·    Esc to close");
        } else {
            self.status.set_text(text);
        }
        let busy = self.busy();
        self.find.set_label(if busy { "Stop" } else { "Search" });
        self.find
            .set_sensitive(!self.field.text().trim().is_empty());
        let pages = self.pages.borrow();
        self.previous
            .set_sensitive(!busy && !pages.cursors.is_empty());
        self.next.set_sensitive(!busy && pages.next.is_some());
    }
    fn invalidate(&self) {
        self.queued.set(false);
        if let Some(n) = self.pending.take() {
            self.cancel.set(Some(n));
            emit(&self.tx, Event::HistorySearch);
        }
        self.pages.replace(Pages::default());
        self.clear();
        self.sync(HINT);
    }
    fn close(&self) {
        self.dialog.set_visible(false);
        self.field.set_text("");
        self.invalidate();
    }
    fn page(&self, forward: Option<bool>) {
        if self.busy() || self.field.text().trim().is_empty() {
            return;
        }
        if let Some(forward) = forward {
            if !self.pages.borrow_mut().move_by(forward) {
                return;
            }
        } else {
            self.pages.replace(Pages::default());
        }
        self.clear();
        self.queued.set(true);
        self.sync("Searching Codex messages…");
        self.field.grab_focus_without_selecting();
        emit(&self.tx, Event::HistorySearch);
    }
    fn select(&self, row: &gtk::ListBoxRow) {
        let id = row.widget_name().to_string();
        let query = self.field.text().trim().to_owned();
        self.close();
        emit(&self.tx, Event::HistoryHit(id, query));
    }
    fn answer(&self, n: u64, v: &Value) {
        if self.pending.get() != Some(n) {
            return;
        }
        self.pending.set(None);
        let result = &v["result"];
        let Some(data) = result["data"].as_array() else {
            self.sync(if v["error"]["code"] == -32601 {
                "This Codex server does not support message search."
            } else {
                "Search failed. Try again or check the Codex connection."
            });
            return;
        };
        let term = self.field.text();
        let mut count = 0;
        for result in data.iter().take(SIZE) {
            if let Some(item) = row(result, term.trim()) {
                self.list.append(&item);
                count += 1;
            }
        }
        self.pages.borrow_mut().received(result);
        let page = self.pages.borrow().cursors.len() + 1;
        if count == 0 {
            self.sync("No matching messages on this page.");
        } else {
            self.list.select_row(self.list.row_at_index(0).as_ref());
            self.sync(&format!(
                "Page {page}   ·   {count} {}   ·   ↑ ↓ select   ↵ open",
                if count == 1 { "chat" } else { "chats" }
            ));
        }
    }
}

#[derive(Clone)]
pub struct Search {
    pub button: gtk::Button,
    state: Rc<State>,
}

impl Search {
    pub fn new(parent: &gtk::ApplicationWindow, tx: &Sender) -> Self {
        let button = icons::button("edit-find-symbolic");
        button.add_css_class("minor");
        button.set_tooltip_text(Some("Search Codex messages  ·  Ctrl+Shift+F"));
        button.update_property(&[gtk::accessible::Property::Label("Search Codex messages")]);
        let dialog = gtk::Window::builder()
            .transient_for(parent)
            .destroy_with_parent(true)
            .modal(true)
            .title("Search Codex messages")
            .default_width(645)
            .default_height(458)
            .build();
        dialog.add_css_class("history-search");
        let body = gtk::Box::new(V, 9);
        body.set_margin_start(16);
        body.set_margin_end(22);
        body.set_margin_top(14);
        body.set_margin_bottom(37);
        let head = gtk::Box::new(H, 8);
        let label = ui::label("CODEX   /   MESSAGE SEARCH", "section");
        label.set_hexpand(true);
        head.append(&label);
        head.append(&ui::label("Ctrl + Shift + F", "minor"));
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close  ·  Esc"));
        head.append(&close);
        body.append(&head);
        let controls = gtk::Box::new(H, 7);
        let field = gtk::Entry::builder()
            .placeholder_text("Words or phrase  ·  Enter to search")
            .max_length(512)
            .input_hints(gtk::InputHints::PRIVATE | gtk::InputHints::NO_SPELLCHECK)
            .build();
        field.set_enable_undo(false);
        let plate = press::plate(&field, &field, Style::Field);
        plate.set_hexpand(true);
        controls.append(&plate);
        let find = gtk::Button::with_label("Search");
        find.add_css_class("history-submit");
        controls.append(&find);
        body.append(&controls);
        let list = gtk::ListBox::new();
        list.set_activate_on_single_click(true);
        let empty = gtk::Label::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .wrap(true)
            .max_width_chars(46)
            .justify(gtk::Justification::Center)
            .build();
        empty.add_css_class("minor");
        list.set_placeholder(Some(&empty));
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .margin_start(5)
            .margin_top(4)
            .margin_bottom(4)
            .margin_end(13)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        let panel = press::plate(&scroll, &list, Style::Panel);
        panel.set_vexpand(true);
        body.append(&panel);
        let foot = gtk::Box::new(H, 6);
        foot.add_css_class("history-footer");
        let status = ui::label(HINT, "minor");
        status.set_hexpand(true);
        status.set_wrap(true);
        status.set_max_width_chars(40);
        foot.append(&status);
        let previous = gtk::Button::with_label("‹ Prev");
        previous.set_tooltip_text(Some("Previous page  ·  Page Up"));
        let next = gtk::Button::with_label("Next ›");
        next.set_tooltip_text(Some("Next page  ·  Page Down"));
        foot.append(&previous);
        foot.append(&next);
        body.append(&foot);
        dialog.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        let css = gtk::CssProvider::new();
        css.load_from_string(
            "
            .history-search list {background:transparent;}
            .history-search entry {padding:6px 12px;color:#f4f1d9;}
            .history-search entry placeholder {color:#abcbab;}
            .history-search row {border-left:3px solid transparent;padding:8px 11px;}
            .history-search row:hover {background:#0b3522;}
            .history-search row:selected {background:#103c25;border-left-color:#86ee76;}
            .history-search row label {font-size:13px;color:#d4dfcb;}
            .history-search row label.history-title {font-weight:700;color:#f4f1d9;}
            .history-search row:selected label.history-title {color:#86ee76;}
            .history-search .product-icon {color:#86ee76;}
            .history-search .history-footer {background:#031c10;}
            .history-search button.history-submit {border:1px solid #388a51; color:#86ee76;}
            .history-search button:disabled label {color:#789478;}
            .history-search button {padding:4px 9px;}
        ",
        );
        gtk::style_context_add_provider_for_display(
            &button.display(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
        let state = Rc::new(State {
            tx: tx.clone(),
            dialog,
            field,
            find,
            list,
            scroll,
            status,
            empty,
            previous,
            next,
            pages: RefCell::default(),
            queued: Cell::new(false),
            pending: Cell::new(None),
            cancel: Cell::new(None),
        });
        state.sync(HINT);
        let weak = Rc::downgrade(&state);
        state.field.connect_changed(move |_| {
            if let Some(s) = weak.upgrade() {
                s.invalidate();
            }
        });
        let weak = Rc::downgrade(&state);
        state.field.connect_activate(move |_| {
            if let Some(s) = weak.upgrade() {
                if let Some(r) = s.list.selected_row() {
                    s.select(&r);
                } else {
                    s.page(None)
                }
            }
        });
        let weak = Rc::downgrade(&state);
        state.list.connect_row_activated(move |_, r| {
            if let Some(s) = weak.upgrade() {
                s.select(r);
            }
        });
        let weak = Rc::downgrade(&state);
        state.find.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                if s.busy() {
                    s.invalidate();
                    s.sync("Search stopped.");
                } else {
                    s.page(None);
                }
            }
        });
        for (b, forward) in [(&state.previous, false), (&state.next, true)] {
            let weak = Rc::downgrade(&state);
            b.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.page(Some(forward));
                }
            });
        }
        let weak = Rc::downgrade(&state);
        close.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                s.close();
            }
        });
        let weak = Rc::downgrade(&state);
        state.dialog.connect_close_request(move |_| {
            if let Some(s) = weak.upgrade() {
                s.close();
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(&state);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(s) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::Escape => s.close(),
                gdk::Key::Page_Up | gdk::Key::Page_Down => s.page(Some(key == gdk::Key::Page_Down)),
                gdk::Key::Down | gdk::Key::Up => {
                    let at = s.list.selected_row().map_or(-1, |r| r.index());
                    let i = if key == gdk::Key::Down {
                        at + 1
                    } else {
                        (at - 1).max(0)
                    };
                    if let Some(r) = s.list.row_at_index(i) {
                        s.list.select_row(Some(&r));
                        r.grab_focus();
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        state.dialog.add_controller(keys);
        let weak = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                s.dialog.present();
                s.field.grab_focus();
            }
        });
        let search = Self { button, state };
        let shortcut = search.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| {
            if matches!(key, gdk::Key::F | gdk::Key::f)
                && mods.contains(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
            {
                shortcut.open();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        parent.add_controller(keys);
        search
    }
    pub fn open(&self) {
        self.button.emit_clicked();
    }
    pub fn reset(&self) {
        self.state.close();
    }
    pub fn response(&self, n: u64, v: &Value) {
        self.state.answer(n, v);
    }
}

impl Client {
    pub fn history_search(&mut self) {
        let state = self.ui.history_search.state.clone();
        if let Some(n) = state.cancel.take() {
            self.pending.remove(&n);
            if self.ready {
                self.request(
                    Request::HistorySearch(0),
                    "thread/search/cancel",
                    json!({"requestId":n}),
                );
            }
        }
        if !state.queued.replace(false) {
            return;
        }
        if !self.ready {
            state.sync("Codex is offline. Reopen this window to reconnect.");
            return;
        }
        let n = self.serial + 1;
        state.pending.set(Some(n));
        let params = state.pages.borrow().params(&state.field.text());
        self.request(Request::HistorySearch(n), "thread/search", params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_always_scopes_to_the_current_account_and_skips_archives() {
        let pages = Pages::default();
        let p = pages.params("  preview  ");
        assert_eq!(p["currentAccountOnly"], true);
        assert_eq!(p["archived"], false);
        assert_eq!(p["searchTerm"], "preview");
        assert!(p["cursor"].is_null());
    }
    #[test]
    fn paging_keeps_opaque_cursors_and_stops_loops() {
        let mut pages = Pages::default();
        let response = json!({"nextCursor":"&/1?"});
        pages.received(&response);
        assert!(pages.move_by(true));
        assert_eq!(pages.params("abc")["cursor"], "&/1?");
        pages.received(&response);
        assert!(!pages.move_by(true));
        assert!(pages.move_by(false));
        assert!(pages.params("abc")["cursor"].is_null());
        assert!(!pages.move_by(false));
    }
    #[test]
    fn snippet_offsets_are_utf8_bytes_and_queries_are_literal() {
        let (s, span) = highlight(&format!("{}\0\n<Łódź> [a*]", "灯".repeat(90)), "ŁÓDŹ");
        let (a, b) = span.unwrap();
        assert_eq!(&s[a as usize..b as usize], "Łódź");
        assert!(s.starts_with('…'));
        assert!(s.ends_with("<Łódź> [a*]"));
        assert!(!s.contains('\0'));
        assert!(highlight("[a*]", "[a*]").1.is_some());
        assert!(highlight("abc", "[a*]").1.is_none());
    }
}
