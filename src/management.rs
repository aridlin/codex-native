//! Local pins and Codex thread actions. Buttons capture a stable backend ID, account
//! epoch and library view. A list index is never used for a mutation.
pub(crate) mod batch;

use crate::{
    Client, Event, Phase, Request as Rpc, Sender, chat, emit, inbox,
    inbox::full_name,
    press,
    server::{self, Reviewer},
    transcript::string,
    ui,
};
use gtk::{gdk, glib, prelude::*};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct Target {
    login: u64,
    archived: bool,
    id: String,
    name: String,
    cwd: String,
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
            cwd: string(&row["cwd"]).into(),
        })
    }

    fn current<'a>(&self, login: u64, inbox: &'a inbox::Inbox) -> Option<&'a Value> {
        if self.login != login || self.archived != inbox.archived {
            return None;
        }
        inbox.codex_rows().find(|row| {
            !inbox::web(row)
                && row["id"] == self.id
                && string(&row["cwd"]) == self.cwd
                && full_name(row) == self.name
        })
    }
}

// A fork copies a prefix of a saved thread. The text for editing stays in
// memory and is only placed into the new editor once the child is verified.
#[derive(Clone, Debug)]
pub(crate) enum Boundary {
    End,
    Before { turn: String, draft: String },
    Through(String),
}
impl Boundary {
    fn apply(&self, params: &mut Value) -> Option<()> {
        let (key, turn) = match self {
            Self::End => return Some(()),
            Self::Before { turn, .. } => ("beforeTurnId", turn),
            Self::Through(turn) => ("lastTurnId", turn),
        };
        if !inbox::valid_id(turn) {
            return None;
        }
        params[key] = json!(turn);
        Some(())
    }
}

#[derive(Clone, Debug)]
enum Edit {
    Rename(String),
    Branch(String, Boundary),
    Fork(String, Reviewer, Boundary),
    NameBranch(String),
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
            Edit::Rename(name) | Edit::NameBranch(name)
                if !self.target.archived && valid_name(name) =>
            {
                Some(("thread/name/set", json!({"threadId":id,"name":name.trim()})))
            }
            Edit::Branch(name, _) if !self.target.archived && valid_name(name) => {
                // The sidebar status can be stale, e.g. after a turn from the phone.
                Some(("thread/read", json!({"threadId":id,"includeTurns":false})))
            }
            Edit::Fork(name, reviewer, at) if !self.target.archived && valid_name(name) => {
                let mut params = json!({
                    "threadId":id, "ephemeral":false, "excludeTurns":true,
                    "deferGoalContinuation":true, "sandbox":"read-only",
                    "approvalPolicy":"on-request", "approvalsReviewer":reviewer.wire(),
                    "config":{"features.default_mode_request_user_input":true,
                              "features.step_model_switching":true}
                });
                at.apply(&mut params)?;
                Some(("thread/fork", params))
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

const BUSY: &str = "Wait for this chat to finish before branching.";

fn branch_name(source: &str) -> String {
    let title: String = source
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    format!("Branch · {}", title.trim())
}

fn branch_source(target: &Target, row: &Value) -> Result<(), &'static str> {
    if row["id"] != target.id
        || row["cwd"] != target.cwd
        || row["ephemeral"] == true
        || inbox::web(row)
        || !std::path::Path::new(&target.cwd).is_absolute()
    {
        return Err(
            "Could not verify the saved Codex chat and its folder. Refresh Recent and try again.",
        );
    }
    match string(&row["status"]["type"]) {
        "idle" | "notLoaded" => Ok(()),
        "active" => Err(BUSY),
        _ => Err("Codex could not confirm the chat is idle. Open it and try again."),
    }
}

fn confirmed_fork<'a>(target: &Target, result: &'a Value, reviewer: Reviewer) -> Option<&'a Value> {
    let row = &result["thread"];
    let id = string(&row["id"]);
    (inbox::valid_id(id)
        && id != target.id
        && !inbox::web(row)
        && row["forkedFromId"] == target.id
        && row["cwd"] == target.cwd
        && row["ephemeral"] == false
        && row["attachedToThreadId"].is_null()
        && row["status"]["type"] == "idle"
        && server::check_session(result, false, reviewer).is_ok())
    .then_some(row)
}

#[derive(Clone)]
enum Op {
    Mute {
        login: u64,
        web: bool,
        id: String,
        quiet: bool,
    },
    ToggleMute,
    Mark(crate::receipts::Mark),
    Section(crate::sections::Action),
    Message(String, Boundary),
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
pub fn toggle_mute() -> Event {
    Event::Manage(Action(Op::ToggleMute))
}

fn dispatch(tx: &Sender, op: Op) {
    emit(tx, Event::Manage(Action(op)));
}
pub(crate) fn branch_message(tx: &Sender, source: String, at: Boundary) {
    dispatch(tx, Op::Message(source, at));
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

// Pin and mute indicators share the age slot to preserve title space.
pub fn row_menu(line: &gtk::Box, when: &str, row: &Value, client: &Client, badge: &gtk::Label) {
    let login = client.login;
    let archived = client.inbox.archived;
    let tx = &client.active.tx;
    let target = Target::new(login, archived, row);
    let web = inbox::web(row);
    let id = string(&row["id"]);
    if !inbox::valid_id(id) || (web && archived) {
        line.append(&ui::label(when, "muted"));
        return;
    }
    let pinned = row["pinned"] == true;
    let quiet = !archived && client.active.receipts.alerts.muted(web, id);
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
    let mut hints = vec![];
    if pinned {
        hints.push("Pinned");
    }
    if quiet {
        hints.push("Muted");
    }
    if !when.is_empty() {
        hints.push(when);
    }
    hints.push("Right-click for chat actions");
    let hint = hints.join(" · ");
    actions.set_tooltip_text(Some(&hint));
    actions.update_property(&[gtk::accessible::Property::Label(&hint)]);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 3);
    if pinned {
        body.append(&pin_icon());
    }
    if quiet {
        let bell = crate::icons::icon("chat-muted");
        bell.add_css_class("action-dots");
        body.append(&bell);
    }
    if !pinned && !quiet {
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
    let can_move_first = row["canMoveFirst"] == true;
    let thread = id.to_owned();
    let receipts = client.active.receipts.fork();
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
                menu_item(
                    &menu,
                    &list,
                    &tx,
                    "Branch into new chat…",
                    ask(Edit::Branch(branch_name(&target.name), Boundary::End)),
                );
                menu_item(
                    &menu,
                    &list,
                    &tx,
                    "Move to section…",
                    Op::Section(crate::sections::Action::Move(login, target.id.clone())),
                );
                if can_move_first {
                    menu_item(
                        &menu,
                        &list,
                        &tx,
                        "Move to top",
                        Op::Section(crate::sections::Action::First(login, target.id.clone())),
                    );
                }
                menu_item(&menu, &list, &tx, "Archive…", ask(Edit::Archive));
            }
        }
        if !archived {
            // Menus can be reopened after the server changes a receipt,
            // without rebuilding the sidebar row. Capture it on each show.
            let mark = gtk::Button::new();
            let label = ui::label("Mark as unread", "");
            mark.set_child(Some(&label));
            let choice = std::rc::Rc::new(std::cell::RefCell::new(None));
            let next = choice.clone();
            let receipts = receipts.fork();
            let id = thread.clone();
            menu.connect_show(move |_| {
                let action = receipts.toggle(login, web, &id);
                label.set_text(action.label());
                next.replace(Some(action));
            });
            let mark_tx = tx.clone();
            let weak = menu.downgrade();
            mark.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    menu.popdown()
                }
                if let Some(action) = choice.take() {
                    dispatch(&mark_tx, Op::Mark(action))
                }
            });
            list.append(&mark);
            menu_item(
                &menu,
                &list,
                &tx,
                if quiet { "Unmute chat" } else { "Mute chat" },
                Op::Mute {
                    login,
                    web,
                    id: thread.clone(),
                    quiet: !quiet,
                },
            );
        }
        if let Some(target) = &target {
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
        if !archived && !web {
            // A full chat menu can be taller than the space above or
            // below its row. Open beside the drawer on short screens.
            let weak = button.downgrade();
            menu.connect_show(move |menu| {
                let short = weak
                    .upgrade()
                    .and_then(|b| b.root())
                    .and_downcast::<gtk::Window>()
                    .is_some_and(|w| w.height() < 680);
                menu.set_position(if short {
                    gtk::PositionType::Right
                } else {
                    gtk::PositionType::Bottom
                });
            });
        }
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
        Edit::Rename(_) | Edit::NameBranch(_) => (
            "Rename Codex chat",
            "SAVE",
            "Choose a name for this conversation.",
        ),
        Edit::Branch(_, Boundary::Before { .. }) => (
            "Edit in new chat",
            "EDIT",
            "Keep the history before this turn and put your text in a new draft. Reattach any files you need. The original chat and draft stay intact. The same folder opens read-only with Browser off. Nothing is sent.",
        ),
        Edit::Branch(_, Boundary::Through(_)) => (
            "Branch from this turn",
            "BRANCH",
            "Copy the conversation through this turn, leaving later messages and drafts in the original chat. Both chats share the same files. The branch opens read-only with Browser off. No prompt runs.",
        ),
        Edit::Branch(..) | Edit::Fork(..) => (
            "Branch into new chat",
            "BRANCH",
            "Copy the saved conversation into a new chat in the same folder. Files stay shared and drafts stay in their original chats. The branch opens read-only with Browser off. No prompt runs.",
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
    let entry = if matches!(request.edit, Edit::Rename(_) | Edit::Branch(..)) {
        let field = gtk::Entry::new();
        let branch = matches!(request.edit, Edit::Branch(..));
        if branch {
            body.append(&ui::label("NEW CHAT NAME", "section"));
        }
        field.set_placeholder_text(Some(if branch { "New chat name" } else { "Chat name" }));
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
        field.set_text(match &request.edit {
            Edit::Branch(name, _) => name,
            _ => &request.target.name,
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
            let name = entry.text().trim().to_owned();
            if let Edit::Branch(title, _) = &mut request.edit {
                *title = name;
            } else {
                request.edit = Edit::Rename(name);
            }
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

    pub fn branch_open_chat(&mut self) {
        self.branch_at(Boundary::End);
    }

    fn branch_at(&mut self, at: Boundary) {
        let Some(target) = self
            .active
            .id
            .as_deref()
            .and_then(|id| self.inbox.codex_rows().find(|r| r["id"] == id))
            .and_then(|row| Target::new(self.login, self.inbox.archived, row))
            .filter(|t| !t.archived)
        else {
            self.ui.message(
                "Open a saved Codex chat from Recent to create a branch.",
                true,
            );
            return;
        };
        let edit = Edit::Branch(branch_name(&target.name), at);
        self.manage(Action(Op::Ask(Request { target, edit })));
    }
    pub fn branching_current(&self) -> bool {
        self.management_request().is_some_and(|r| {
            matches!(r.edit, Edit::Branch(..) | Edit::Fork(..)) && self.current_target(&r.target)
        })
    }

    fn branch_busy(&self, target: &Target) -> bool {
        self.has_background_task(&target.id)
            || (self.current_target(target)
                && (self.active.phase != Phase::Idle || self.active.flow.queued(&target.id)))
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
            if self.branching_current() && self.active.phase == Phase::Idle {
                self.ui.send.set_sensitive(false);
            }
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

    fn mute_chat(&mut self, web: bool, id: &str, quiet: bool) {
        match self.active.receipts.alerts.set_mute(web, id, quiet) {
            Ok(saved) => {
                self.render_list();
                self.ui.message(
                    match (quiet, saved) {
                        (true, true) => "Chat muted · alerts still appear in Activity",
                        (true, false) => {
                            "Chat muted for this session · alerts still appear in Activity"
                        }
                        (false, _) => "Chat unmuted · desktop notification settings apply",
                    },
                    false,
                );
            }
            Err(_) => self
                .ui
                .message("Could not save this chat’s notification setting.", true),
        }
    }

    pub fn manage(&mut self, Action(op): Action) {
        if let Op::Mute {
            login,
            web,
            id,
            quiet,
        } = op
        {
            if self.login == login
                && !self.inbox.archived
                && self
                    .chats
                    .iter()
                    .any(|r| inbox::web(r) == web && r["id"] == id)
            {
                self.mute_chat(web, &id, quiet);
            }
            return;
        }
        if let Op::ToggleMute = op {
            if self.foreground {
                let web = self.web.active;
                let current = if web { &self.web.id } else { &self.active.id };
                if let Some(id) = current.clone().filter(|id| inbox::valid_id(id)) {
                    self.mute_chat(web, &id, !self.active.receipts.alerts.muted(web, &id));
                } else {
                    self.ui
                        .message("Open a saved chat to change its notifications.", false);
                }
            }
            return;
        }
        if let Op::Mark(mark) = op {
            return self.mark_chat(mark);
        }
        if let Op::Section(a) = op {
            return self.section_action(a);
        }
        if let Op::Message(source, at) = op {
            if !self.web.active && self.active.id.as_ref() == Some(&source) {
                self.branch_at(at);
            }
            return;
        }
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
        let branch =
            matches!(&op, Op::Ask(r) | Op::Commit(r) if matches!(r.edit, Edit::Branch(..)));
        if !self.ready
            || (self.active.phase != Phase::Idle && !(branch && self.can_navigate()))
            || self.web.pending == Some(chat::Action::Send)
            || self.management_request().is_some()
        {
            if branch {
                self.ui.message(
                    if self.ready {
                        "Wait for the current operation to finish before branching."
                    } else {
                        "Codex is offline. Reconnect before branching."
                    },
                    true,
                );
            }
            self.ui.archive.set_active(self.inbox.archived);
            return;
        }
        let target = match &op {
            Op::Mute { .. }
            | Op::ToggleMute
            | Op::Pin { .. }
            | Op::Message(..)
            | Op::Section(_)
            | Op::Mark(_) => unreachable!(),
            Op::View(archived) => {
                if *archived != self.ui.archive.is_active() || self.inbox.archived == *archived {
                    return;
                }
                self.inbox.archived = *archived;
                self.inbox.scope = None;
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
        if branch && self.branch_busy(target) {
            self.ui.message(BUSY, true);
            return;
        }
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
            && let Some(reason) = self.archive_blocker(target, row)
        {
            self.ui.message(
                match reason {
                    batch::Blocker::Draft => "Send or clear this chat’s draft before archiving it.",
                    batch::Blocker::Active => "Wait for this chat to finish before archiving it.",
                    batch::Blocker::Task | batch::Blocker::Pending => {
                        "This chat has a draft or an open task. Finish it before archiving."
                    }
                },
                true,
            );
            return;
        }
        match op {
            Op::Ask(req) => dialog(&self.ui.window, &self.active.tx, req, row),
            Op::Commit(req) => {
                if let Some((method, params)) = req.rpc() {
                    if branch {
                        self.ui.message("Checking saved chat…", false);
                    }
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
            if matches!(req.edit, Edit::NameBranch(_)) {
                self.list(false);
                self.ui.message(
                    "Branch created, but Codex could not save its name. Rename it from Recent.",
                    true,
                );
                return;
            }
            if matches!(req.edit, Edit::Branch(..) | Edit::Fork(..))
                && matches!(reply["error"]["code"].as_i64(), Some(-32601 | -32602))
            {
                self.ui.message("This Codex backend does not support safe branching. Update Codex and try again.", true);
                return;
            }
            let reason = reply["error"]["message"]
                .as_str()
                .unwrap_or("The server did not confirm the requested chat change.");
            self.ui.message(&reason.replace('\0', "�"), true);
            return;
        }
        let current = self.current_target(&req.target);
        let id = &req.target.id;
        let message = match &req.edit {
            Edit::Branch(name, at) => {
                if self.branch_busy(&req.target) {
                    self.ui.message(BUSY, true);
                    return;
                }
                if req.target.current(self.login, &self.inbox).is_none() {
                    self.ui.message(
                        "The source chat changed. Reopen its menu and try again.",
                        true,
                    );
                    return;
                }
                if let Err(message) = branch_source(&req.target, &reply["result"]["thread"]) {
                    self.ui.message(message, true);
                    return;
                }
                let fork = Request {
                    target: req.target,
                    edit: Edit::Fork(name.clone(), self.ui.reviewer(), at.clone()),
                };
                if let Some((method, params)) = fork.rpc() {
                    self.ui.message("Creating branch…", false);
                    self.request(Rpc::Manage(fork), method, params);
                }
                return;
            }
            Edit::Fork(name, reviewer, at) => {
                self.open_branch(&req.target, name, *reviewer, at, &reply["result"]);
                return;
            }
            Edit::Rename(name) | Edit::NameBranch(name) => {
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
                if matches!(req.edit, Edit::NameBranch(_)) {
                    if current {
                        "Branch created · Read only · Browser off"
                    } else {
                        "Branch created in Recent. Your current chat is still open."
                    }
                } else {
                    "Chat renamed"
                }
            }
            Edit::Archive => {
                self.moved(&req.target);
                "Chat archived · restore it from Archive"
            }
            Edit::Restore => {
                self.moved(&req.target);
                "Chat restored to Recent"
            }
        };
        self.render_list();
        self.list(false);
        self.ui.message(message, false);
    }

    fn moved(&mut self, target: &Target) {
        let id = &target.id;
        self.inbox.codex.retain(|r| string(&r["id"]) != id);
        if !target.archived {
            self.forget_visit(id);
            if self.current_target(target)
                && self.active.phase == Phase::Idle
                && !self.draft_present()
            {
                self.reset();
            }
            self.inbox.pins.discard_row(id);
        }
    }

    fn open_branch(
        &mut self,
        source: &Target,
        name: &str,
        reviewer: Reviewer,
        at: &Boundary,
        result: &Value,
    ) {
        let Some(row) = confirmed_fork(source, result, reviewer) else {
            self.list(false);
            self.ui.message(
                "Could not verify a separate read-only branch. Check Recent before trying again.",
                true,
            );
            return;
        };
        let id = string(&row["id"]);
        if self.active.id.as_deref() == Some(id) || self.has_other_work(id) {
            self.ui.message(
                "Codex returned an existing chat. No chat was opened or renamed.",
                true,
            );
            return;
        }
        // The usual navigation path parks drafts, including any unsent files.
        // A fork already has an attached, verified session, unlike a history row.
        self.navigate(Some(row.clone()));
        if !self.web.active && self.active.id.as_deref() == Some(id) {
            self.active.attached = true;
            self.active.active_model = string(&result["model"]).to_owned();
            self.ui.mode.set_selected(0);
            self.ui.browser.set_active(false);
            if let Boundary::Before { draft, .. } = at
                && !self.draft_present()
            {
                let buffer = self.ui.prompt.buffer();
                buffer.begin_irreversible_action();
                buffer.set_text(draft);
                buffer.end_irreversible_action();
                buffer.place_cursor(&buffer.end_iter());
                self.ui.prompt.grab_focus();
                self.ui.prompt.scroll_mark_onscreen(&buffer.get_insert());
            }
        }
        // A normal fork has the same preview as its source and no name.
        if let Some(target) = Target::new(self.login, false, row) {
            let rename = Request {
                target,
                edit: Edit::NameBranch(name.to_owned()),
            };
            if let Some((method, params)) = rename.rpc() {
                self.request(Rpc::Manage(rename), method, params);
            }
        }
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
    fn branch_checks_live_state_then_forks_by_id_without_starting_work() {
        let name = branch_name("One\n");
        assert_eq!(name, "Branch · One");
        let read = Edit::Branch(name.clone(), Boundary::End);
        assert!(request(read.clone(), true).rpc().is_none());
        assert_eq!(
            request(read, false).rpc(),
            Some((
                "thread/read",
                json!({"threadId":"thread-41","includeTurns":false})
            ))
        );
        for reviewer in [Reviewer::Automatic, Reviewer::Manual] {
            let fork = Edit::Fork(name.clone(), reviewer, Boundary::End);
            assert!(request(fork.clone(), true).rpc().is_none());
            let (method, args) = request(fork, false).rpc().unwrap();
            assert_eq!(method, "thread/fork");
            assert_eq!(args["threadId"], "thread-41");
            assert_eq!(args["sandbox"], "read-only");
            assert_eq!(args["approvalsReviewer"], reviewer.wire());
            assert_eq!(args["approvalPolicy"], "on-request");
            assert_eq!(args["excludeTurns"], true);
            assert_eq!(args["deferGoalContinuation"], true);
            assert_eq!(args["ephemeral"], false);
            for key in [
                "path",
                "cwd",
                "input",
                "dynamicTools",
                "developerInstructions",
                "beforeTurnId",
                "lastTurnId",
            ] {
                assert!(args.get(key).is_none());
            }
        }
    }

    #[test]
    fn message_forks_only_send_one_turn_boundary_and_never_draft_text() {
        let branch = |at| request(Edit::Fork("New".into(), Reviewer::Automatic, at), false).rpc();
        let edit = |id: &str| Boundary::Before {
            turn: id.to_owned(),
            draft: "local draft".into(),
        };
        assert!(branch(edit("")).is_none());
        assert!(branch(Boundary::Through("bad id".into())).is_none());
        for (at, key) in [
            (edit("t2"), "beforeTurnId"),
            (Boundary::Through("t2".into()), "lastTurnId"),
        ] {
            let (method, mut p) = branch(at).unwrap();
            assert_eq!(method, "thread/fork");
            assert_eq!(p.as_object_mut().unwrap().remove(key).unwrap(), "t2");
            assert_eq!(p, branch(Boundary::End).unwrap().1);
        }
    }

    #[test]
    fn branch_rejects_an_active_or_changed_source() {
        let mut row = json!({"id":"source", "cwd":"/example", "status":{"type":"notLoaded"}});
        let target = Target::new(1, false, &row).unwrap();
        assert!(branch_source(&target, &row).is_ok());
        row["status"]["type"] = json!("active");
        assert_eq!(branch_source(&target, &row), Err(BUSY));
        row["status"]["type"] = json!("idle");
        assert!(branch_source(&target, &row).is_ok());
        row["cwd"] = json!("/other");
        assert!(branch_source(&target, &row).is_err());
        row["cwd"] = json!("/example");
        row["id"] = json!("other");
        assert!(branch_source(&target, &row).is_err());
    }

    #[test]
    fn only_a_verified_read_only_child_can_be_opened_and_named() {
        let target = Target::new(1, false, &json!({"id":"source","cwd":"/example"})).unwrap();
        let result = json!({
            "thread":{"id":"child","cwd":"/example","forkedFromId":"source",
                "status":{"type":"idle"},"ephemeral":false},
            "sandbox":{"type":"readOnly"},"approvalPolicy":"on-request","approvalsReviewer":"user"
        });
        let valid = |reply: &Value| confirmed_fork(&target, reply, Reviewer::Manual).is_some();
        assert!(valid(&result));
        assert!(confirmed_fork(&target, &result, Reviewer::Automatic).is_none());
        for (field, value) in [
            ("id", json!("source")),
            ("forkedFromId", json!("other")),
            ("attachedToThreadId", json!("source")),
            ("ephemeral", json!(true)),
            ("cwd", json!("/other")),
            ("status", json!({"type":"active"})),
        ] {
            let mut changed = result.clone();
            changed["thread"][field] = value;
            assert!(!valid(&changed));
        }
        let mut writable = result.clone();
        writable["sandbox"]["type"] = json!("workspaceWrite");
        assert!(!valid(&writable));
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
