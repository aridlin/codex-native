//! Local pins and Codex thread actions. Buttons capture a stable backend ID, account
//! epoch and library view. A list index is never used for a mutation.
use crate::{
    Client, Event, Phase, Request as Rpc, Sender, chat, emit, inbox, inbox::full_name, press,
    transcript::string, ui,
};
use gtk::{gdk, glib, prelude::*};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct Target {
    login: u64,
    archived: bool,
    id: String,
    name: String,
}
impl Target {
    fn new(login: u64, archived: bool, row: &Value) -> Option<Self> {
        let id = string(&row["id"]);
        if inbox::web(row) || !inbox::valid_id(id) {
            return None;
        }
        Some(Self {
            login,
            archived,
            id: id.to_owned(),
            name: full_name(row),
        })
    }

    fn current<'a>(&self, login: u64, inbox: &'a inbox::Inbox) -> Option<&'a Value> {
        if self.login != login || self.archived != inbox.archived {
            return None;
        }
        inbox
            .codex_rows()
            .find(|row| !inbox::web(row) && row["id"] == self.id && full_name(row) == self.name)
    }
}

#[derive(Clone, Debug)]
enum Edit {
    Rename(String),
    Archive,
    Restore,
}

#[derive(Clone, Debug)]
pub struct Request {
    target: Target,
    edit: Edit,
}
impl Request {
    fn rpc(&self) -> Option<(&'static str, Value)> {
        let id = &self.target.id;
        match &self.edit {
            Edit::Rename(name) if !self.target.archived && valid_name(name) => {
                Some(("thread/name/set", json!({"threadId":id,"name":name.trim()})))
            }
            Edit::Archive if !self.target.archived => {
                Some(("thread/archive", json!({"threadId":id})))
            }
            Edit::Restore if self.target.archived => {
                Some(("thread/unarchive", json!({"threadId":id})))
            }
            _ => None,
        }
    }
    fn succeeded(&self, reply: &Value) -> bool {
        reply["error"].is_null()
            && reply["result"].is_object()
            && (!matches!(self.edit, Edit::Restore)
                || reply["result"]["thread"]["id"] == self.target.id)
    }
}
fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

#[derive(Clone)]
enum Op {
    View(bool),
    Pin {
        login: u64,
        web: bool,
        id: String,
        pinned: bool,
    },
    Copy(Target, &'static str),
    Ask(Request),
    Commit(Request),
}
#[derive(Clone)]
pub struct Action(Op);
fn dispatch(tx: &Sender, op: Op) {
    emit(tx, Event::Manage(Action(op)));
}

pub fn toggle(tx: &Sender) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::new();
    b.add_css_class("archive-switch");
    b.set_tooltip_text(Some("Browse archived Codex chats"));
    b.update_property(&[gtk::accessible::Property::Label("Archived Codex chats")]);
    let tray = gtk::DrawingArea::new();
    tray.set_content_width(16);
    tray.set_content_height(16);
    tray.set_draw_func(|area, c, w, h| {
        let color = area.color();
        c.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            1.,
        );
        c.translate(f64::from(w - 16) / 2., f64::from(h - 16) / 2.);
        c.set_line_width(1.5);
        c.rectangle(1.5, 2.5, 13., 3.);
        c.move_to(2.5, 6.);
        c.line_to(2.5, 13.5);
        c.line_to(13.5, 13.5);
        c.line_to(13.5, 6.);
        c.move_to(6., 8.5);
        c.line_to(10., 8.5);
        let _ = c.stroke();
    });
    b.set_child(Some(&tray));
    b.connect_state_flags_changed(move |_, _| tray.queue_draw());
    let tx = tx.clone();
    b.connect_toggled(move |b| {
        b.set_tooltip_text(Some(if b.is_active() {
            "Back to recent chats"
        } else {
            "Browse archived Codex chats"
        }));
        dispatch(&tx, Op::View(b.is_active()));
    });
    b
}

fn menu_item(menu: &gtk::Popover, list: &gtk::Box, tx: &Sender, text: &str, op: Op) {
    let button = gtk::Button::new();
    button.set_child(Some(&ui::label(text, "")));
    let pop = menu.downgrade();
    let tx = tx.clone();
    button.connect_clicked(move |_| {
        if let Some(p) = pop.upgrade() {
            p.popdown();
        }
        dispatch(&tx, op.clone());
    });
    list.append(&button);
}

fn pin_icon() -> gtk::DrawingArea {
    let icon = gtk::DrawingArea::new();
    icon.set_content_width(14);
    icon.set_content_height(14);
    icon.add_css_class("action-dots");
    icon.set_draw_func(|area, c, w, h| {
        let color = area.color();
        c.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            1.,
        );
        c.translate(f64::from(w) / 2., f64::from(h) / 2.);
        c.rotate(std::f64::consts::FRAC_PI_4);
        c.rectangle(-3.5, -6., 7., 2.);
        c.rectangle(-2., -4., 4., 4.);
        c.move_to(-2., 0.);
        c.line_to(2., 0.);
        c.line_to(4., 2.);
        c.line_to(-4., 2.);
        c.close_path();
        c.rectangle(-0.75, 2., 1.5, 4.5);
        let _ = c.fill();
    });
    icon
}

// The timestamp shares the button. A pin replaces the age to preserve title space.
pub fn row_menu(
    line: &gtk::Box,
    when: &str,
    row: &Value,
    login: u64,
    archived: bool,
    tx: &Sender,
    badge: &gtk::Label,
) {
    let target = Target::new(login, archived, row);
    let web = inbox::web(row);
    let id = string(&row["id"]);
    if !inbox::valid_id(id) || (web && archived) {
        line.append(&ui::label(when, "muted"));
        return;
    }
    let pinned = row["pinned"] == true;
    let pin = Op::Pin {
        login,
        web,
        id: id.to_owned(),
        pinned: !pinned,
    };
    let actions = gtk::MenuButton::new();
    actions.add_css_class("chat-actions");
    actions.set_has_frame(false);
    actions.set_always_show_arrow(false);
    let hint = if pinned {
        if when.is_empty() {
            "Pinned chat · right-click for actions".to_owned()
        } else {
            format!("Pinned chat · {when} · right-click for actions")
        }
    } else {
        "Chat actions · right-click the chat".to_owned()
    };
    actions.set_tooltip_text(Some(&hint));
    actions.update_property(&[gtk::accessible::Property::Label(&hint)]);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 3);
    if pinned {
        body.append(&pin_icon());
    } else {
        let age = ui::label(when, "muted");
        badge
            .bind_property("visible", &age, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        body.append(&age);
    }
    body.append(&ui::label("⋮", "action-dots"));
    actions.set_child(Some(&body));
    let folder = !string(&row["cwd"]).is_empty();
    let history = !string(&row["path"]).is_empty();
    let tx = tx.clone();
    actions.set_create_popup_func(move |button| {
        let menu = gtk::Popover::new();
        menu.add_css_class("chat-menu");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        list.add_css_class("sources");
        list.append(&ui::label(
            if archived {
                "ARCHIVED CHAT"
            } else if web {
                "CHATGPT CHAT"
            } else {
                "CODEX CHAT"
            },
            "section",
        ));
        if !archived {
            menu_item(
                &menu,
                &list,
                &tx,
                if pinned { "Unpin chat" } else { "Pin chat" },
                pin.clone(),
            );
        }
        if let Some(target) = &target {
            let ask = |edit| {
                Op::Ask(Request {
                    target: target.clone(),
                    edit,
                })
            };
            if archived {
                menu_item(&menu, &list, &tx, "Restore…", ask(Edit::Restore));
            } else {
                menu_item(
                    &menu,
                    &list,
                    &tx,
                    "Rename…",
                    ask(Edit::Rename(String::new())),
                );
                menu_item(&menu, &list, &tx, "Archive…", ask(Edit::Archive));
            }
            list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            for (show, field, label) in [
                (true, "id", "Copy chat ID"),
                (folder, "cwd", "Copy folder path"),
                (history, "path", "Copy history path"),
            ] {
                if show {
                    menu_item(&menu, &list, &tx, label, Op::Copy(target.clone(), field));
                }
            }
        }
        menu.set_child(Some(&list));
        button.set_popover(Some(&menu));
    });
    line.append(&actions);
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(move |gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        actions.popup();
    });
    line.add_controller(click);
}

fn dialog(parent: &gtk::ApplicationWindow, tx: &Sender, request: Request, row: &Value) {
    let (heading, verb, explanation) = match request.edit {
        Edit::Rename(_) => (
            "Rename Codex chat",
            "SAVE",
            "Choose a name for this conversation.",
        ),
        Edit::Archive => (
            "Archive Codex chat?",
            "ARCHIVE",
            "Move this chat out of Recent. Its files stay in place. You can restore the chat from Archive.",
        ),
        Edit::Restore => (
            "Restore Codex chat?",
            "RESTORE",
            "Return this chat to Recent without opening it.",
        ),
    };
    let win = gtk::Window::builder()
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .title(heading)
        .default_width(456)
        .build();
    win.add_css_class("chat-management-dialog");
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(20);
    body.set_margin_end(20);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.append(&ui::label(&heading.to_uppercase(), "section"));
    let name = ui::short(&request.target.name);
    name.set_tooltip_text(Some(&request.target.name));
    name.add_css_class("title");
    body.append(&name);
    let location = ui::short(&format!(
        "{}  ·  {}",
        request.target.id,
        string(&row["cwd"]).replace('\0', "�")
    ));
    location.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    location.set_selectable(true);
    location.add_css_class("minor");
    body.append(&location);
    let note = ui::label(explanation, "");
    note.set_wrap(true);
    note.set_max_width_chars(48);
    body.append(&note);
    let ok = gtk::Button::new();
    press::key(
        &ok,
        &ui::label(verb, "action"),
        if matches!(request.edit, Edit::Archive) {
            press::Style::Danger
        } else {
            press::Style::Primary
        },
    );
    let cancel = gtk::Button::new();
    press::key(&cancel, &ui::label("CANCEL", "action"), press::Style::Key);
    let entry = if matches!(request.edit, Edit::Rename(_)) {
        let field = gtk::Entry::new();
        field.set_text(&request.target.name);
        field.set_placeholder_text(Some("Chat name"));
        field.set_activates_default(true);
        ok.set_sensitive(false);
        let accept = ok.downgrade();
        let initial = request.target.name.clone();
        field.connect_changed(move |input| {
            if let Some(accept) = accept.upgrade() {
                let name = input.text();
                accept.set_sensitive(valid_name(&name) && initial.trim() != name.trim());
            }
        });
        body.append(&press::plate(&field, &field, press::Style::Field));
        Some(field)
    } else {
        None
    };
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.set_halign(gtk::Align::End);
    controls.append(&cancel);
    controls.append(&ok);
    body.append(&controls);
    win.set_child(Some(&body));
    let weak = win.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(win) = weak.upgrade() {
            win.close();
        }
    });
    let weak = win.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(w) = weak.upgrade()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    if let Some(field) = &entry {
        win.set_default_widget(Some(&ok));
        field.grab_focus();
        field.select_region(0, -1);
    } else {
        cancel.grab_focus();
    }
    let weak = win.downgrade();
    let tx = tx.clone();
    ok.connect_clicked(move |button| {
        let Some(win) = weak.upgrade() else {
            return;
        };
        let mut request = request.clone();
        if let Some(entry) = &entry {
            request.edit = Edit::Rename(entry.text().trim().to_owned());
        }
        button.set_sensitive(false);
        win.close();
        dispatch(&tx, Op::Commit(request));
    });
    win.present();
}

impl Client {
    fn management_request(&self) -> Option<&Request> {
        self.pending.values().find_map(|r| match r {
            Rpc::Manage(req) if req.target.login == self.login => Some(req),
            _ => None,
        })
    }

    pub fn management_sync(&self) {
        let pending = self.management_request();
        self.ui.archive.set_sensitive(
            self.ready
                && self.active.phase == Phase::Idle
                && self.web.pending != Some(chat::Action::Send)
                && pending.is_none(),
        );
        if let Some(req) = pending {
            self.ui.list.set_sensitive(false);
            if matches!(req.edit, Edit::Archive)
                && self.active.id.as_ref() == Some(&req.target.id)
                && !self.web.active
            {
                self.ui.prompt.set_editable(false);
                self.ui.send.set_sensitive(false);
                self.ui.attachments.set_sensitive(false);
            }
        }
    }

    pub fn reset_management(&mut self) {
        self.inbox.archived = false;
        self.ui.archive.set_active(false);
        self.ui.search.set_placeholder_text(Some("Search chats"));
        self.cursor = Value::Null;
        for window in gtk::Window::list_toplevels() {
            if let Ok(window) = window.downcast::<gtk::Window>()
                && window.has_css_class("chat-management-dialog")
                && window.transient_for().as_ref()
                    == Some(self.ui.window.upcast_ref::<gtk::Window>())
            {
                window.close();
            }
        }
    }

    pub fn archived_open(&mut self, index: usize) -> bool {
        if !self.inbox.archived {
            return false;
        }
        if let Some(row) = self.chats.get(index)
            && let Some(target) = Target::new(self.login, true, row)
        {
            self.manage(Action(Op::Ask(Request {
                target,
                edit: Edit::Restore,
            })));
        }
        true
    }

    fn current_target(&self, target: &Target) -> bool {
        !self.web.active && self.active.id.as_ref() == Some(&target.id)
    }

    fn draft_present(&self) -> bool {
        self.ui.prompt.buffer().char_count() != 0
            || !self.ui.attachments.is_empty()
            || !self.ui.attachments.ready()
    }

    pub fn manage(&mut self, Action(op): Action) {
        if let Op::Pin {
            login,
            web,
            id,
            pinned,
        } = &op
        {
            if self.login != *login
                || self.inbox.archived
                || !self
                    .chats
                    .iter()
                    .any(|r| inbox::web(r) == *web && string(&r["id"]) == id)
                || self.inbox.pins.contains(*web, id) == *pinned
            {
                return;
            }
            match self.inbox.pins.set(*web, id, *pinned) {
                Ok(saved) => {
                    self.render_list();
                    self.ui.message(
                        match (*pinned, saved) {
                            (true, true) => "Chat pinned",
                            (true, false) => "Chat pinned for this session",
                            (false, _) => "Chat unpinned",
                        },
                        false,
                    );
                }
                Err(()) => self.ui.message(
                    "Could not save your pins. Check the local state folder.",
                    true,
                ),
            }
            return;
        }
        if !self.ready
            || self.active.phase != Phase::Idle
            || self.web.pending == Some(chat::Action::Send)
            || self.management_request().is_some()
        {
            self.ui.archive.set_active(self.inbox.archived);
            return;
        }
        let target = match &op {
            Op::Pin { .. } => unreachable!(),
            Op::View(archived) => {
                if *archived != self.ui.archive.is_active() || self.inbox.archived == *archived {
                    return;
                }
                self.inbox.archived = *archived;
                self.inbox.codex.clear();
                self.inbox
                    .reset_page(self.ui.search.text().trim().to_owned());
                self.ui.search.set_placeholder_text(Some(if *archived {
                    "Search archive"
                } else {
                    "Search chats"
                }));
                self.cursor = Value::Null;
                self.render_list();
                self.list(false);
                return;
            }
            Op::Copy(t, _) => t,
            Op::Ask(r) | Op::Commit(r) => &r.target,
        };
        let Some(row) = target.current(self.login, &self.inbox) else {
            self.ui
                .message("This chat changed. Reopen its menu and try again.", true);
            return;
        };
        if let Op::Copy(_, field) = &op {
            let text = string(&row[*field]);
            if !text.is_empty() && !text.contains('\0') {
                self.ui.window.clipboard().set_text(text);
                self.ui.message(
                    if *field == "id" {
                        "Chat ID copied"
                    } else {
                        "Path copied"
                    },
                    false,
                );
            } else {
                self.ui.message("This chat has no saved path.", true);
            }
            return;
        }
        if let Op::Ask(req) | Op::Commit(req) = &op
            && matches!(req.edit, Edit::Archive)
        {
            if self.current_target(target) && self.draft_present() {
                self.ui
                    .message("Send or clear this chat’s draft before archiving it.", true);
                return;
            }
            if !self.current_target(target) && self.has_other_work(&target.id) {
                self.ui.message(
                    "This chat has a draft or a running task. Open it before archiving.",
                    true,
                );
                return;
            }
            if row["status"]["type"] == "active" {
                self.ui
                    .message("Wait for this chat to finish before archiving it.", true);
                return;
            }
        }
        match op {
            Op::Ask(req) => dialog(&self.ui.window, &self.active.tx, req, row),
            Op::Commit(req) => {
                if let Some((method, params)) = req.rpc() {
                    self.request(Rpc::Manage(req), method, params);
                }
            }
            _ => {}
        }
    }

    pub fn managed(&mut self, req: Request, reply: &Value) {
        if !self.ready || req.target.login != self.login {
            return;
        }
        if !req.succeeded(reply) {
            let reason = reply["error"]["message"]
                .as_str()
                .unwrap_or("The server did not confirm the requested chat change.");
            self.ui.message(&reason.replace('\0', "�"), true);
            return;
        }
        let current = self.current_target(&req.target);
        let id = &req.target.id;
        let message = match &req.edit {
            Edit::Rename(name) => {
                if current {
                    self.ui.title.set_text(name);
                }
                for r in &mut self.inbox.codex {
                    if string(&r["id"]) == id {
                        r["name"] = json!(name);
                    }
                }
                if let Some(r) = self.inbox.pins.rows.get_mut(id) {
                    r["name"] = json!(name);
                }
                "Chat renamed"
            }
            Edit::Archive => {
                if current && self.active.phase == Phase::Idle && !self.draft_present() {
                    self.reset();
                }
                self.inbox.codex.retain(|r| string(&r["id"]) != id);
                self.inbox.pins.discard_row(id);
                "Chat archived · restore it from Archive"
            }
            Edit::Restore => {
                self.inbox.codex.retain(|r| string(&r["id"]) != id);
                "Chat restored to Recent"
            }
        };
        self.render_list();
        self.list(false);
        self.ui.message(message, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(edit: Edit, archived: bool) -> Request {
        let target = Target::new(1, archived, &json!({"id":"thread-41","name":"One"})).unwrap();
        Request { target, edit }
    }

    #[test]
    fn menu_target_is_bound_to_account_view_and_identity_not_index() {
        assert!(Target::new(1, false, &json!({"id":"thread-41","product":"chatgpt"})).is_none());
        assert!(Target::new(1, false, &json!({"id":"../42"})).is_none());
        let t = request(Edit::Archive, false).target;
        let mut b = inbox::Inbox {
            codex: vec![
                json!({"id":"thread-41","name":"One"}),
                json!({"id":"thread-42","name":"Two"}),
            ],
            ..Default::default()
        };
        b.codex.reverse();
        assert_eq!(t.current(1, &b).unwrap()["id"], "thread-41");
        assert!(t.current(2, &b).is_none());
        b.archived = true;
        assert!(t.current(1, &b).is_none());
        b.archived = false;
        b.codex[1]["name"] = json!("Renamed elsewhere");
        assert!(t.current(1, &b).is_none());
        b.codex.clear();
        assert!(t.current(1, &b).is_none());
    }

    #[test]
    fn backend_methods_are_scoped_to_the_correct_view() {
        let id = json!({"threadId":"thread-41"});
        assert_eq!(
            request(Edit::Archive, false).rpc(),
            Some(("thread/archive", id.clone()))
        );
        assert_eq!(
            request(Edit::Restore, true).rpc(),
            Some(("thread/unarchive", id))
        );
        assert!(request(Edit::Restore, false).rpc().is_none());
        assert!(request(Edit::Archive, true).rpc().is_none());
        assert!(request(Edit::Rename("Test".into()), true).rpc().is_none());
    }

    #[test]
    fn rename_rejects_empty_or_control_text_and_trims_outer_spaces() {
        for invalid in ["", "   ", "a\0b", "a\nb"] {
            assert!(request(Edit::Rename(invalid.into()), false).rpc().is_none());
        }
        assert_eq!(
            request(Edit::Rename("  Łódź • 測試  ".into()), false).rpc(),
            Some((
                "thread/name/set",
                json!({"threadId":"thread-41","name":"Łódź • 測試"})
            ))
        );
    }

    #[test]
    fn restore_requires_backend_confirmation_for_the_expected_thread() {
        let restore = request(Edit::Restore, true);
        assert!(!restore.succeeded(&json!({"result":{"thread":{"id":"other"}}})));
        assert!(!restore.succeeded(&json!({"error":{"message":"Unavailable"}})));
        assert!(restore.succeeded(&json!({"result":{"thread":{"id":"thread-41"}}})));
        let archive = request(Edit::Archive, false);
        assert!(!archive.succeeded(&json!({"result":null})));
        assert!(archive.succeeded(&json!({"result":{}})));
    }
}
