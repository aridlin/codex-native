//! Session-only ChatGPT plan access. Retain the host and registration
//! bindings across launches, never the temporary authorization.
use super::*;
use crate::{
    file_lock::{FileLock, read_private},
    press::{self, Style},
};
use native_chat::plan::{Plan, PlanLogin};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Default, Serialize, Deserialize)]
struct Registry {
    host: String,
    accounts: Vec<Binding>,
    welcomed: bool,
}
#[derive(Serialize, Deserialize)]
struct Binding {
    client: String,
    subject: Option<String>,
    #[serde(default)]
    save: bool,
}
impl Registry {
    fn edit<T>(f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        let path = glib::user_config_dir().join("codex-native/chat-plan/registrations.json");
        let _lock = FileLock::private_parent(&path).map_err(|_| Error::InvalidData)?;
        let mut data: Self = match read_private(&path, 64 * 1024).map_err(|_| Error::InvalidData)? {
            None => Self {
                host: format!("urn:uuid:{}", glib::uuid_string_random()),
                ..Default::default()
            },
            Some(raw) => serde_json::from_slice(&raw).map_err(|_| Error::InvalidData)?,
        };
        let res = f(&mut data)?;
        glib::file_set_contents_full(
            &path,
            &serde_json::to_vec(&data).map_err(|_| Error::InvalidData)?,
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|_| Error::InvalidData)?;
        Ok(res)
    }
    fn bind(&mut self, client: &str, subject: Option<&str>) -> Result<usize, Error> {
        let index = self
            .accounts
            .iter()
            .position(|a| a.client == client)
            .unwrap_or_else(|| {
                self.accounts.push(Binding {
                    client: client.into(),
                    subject: None,
                    save: false,
                });
                self.accounts.len() - 1
            });
        if let Some(sub) = subject {
            let digest =
                glib::compute_checksum_for_data(glib::ChecksumType::Sha256, sub.as_bytes())
                    .ok_or(Error::Login)?
                    .to_string();
            let account = &mut self.accounts[index];
            if account.subject.as_ref().is_some_and(|s| s != &digest) {
                return Err(Error::Login);
            }
            account.subject = Some(digest);
        }
        Ok(index + 1)
    }
}
pub struct Direct {
    pub transport: Arc<Plan>,
    pub index: usize,
    pub parents: HashMap<String, String>,
    pub models: HashMap<String, String>,
    pub latest_model: Option<String>,
    pub(super) loaded: history::Loaded,
}
impl Account {
    pub fn using_plan(&self) -> bool {
        self.direct.is_some()
    }
    pub fn saving_history(&self) -> bool {
        self.direct
            .as_ref()
            .is_some_and(|d| d.loaded.storage.is_some())
    }
    pub fn uses_native(&self) -> bool {
        registered() || self.using_plan() || self.signing_in()
    }
}
impl Client {
    fn plan_available(&self) -> bool {
        !registered()
            && self.web.active
            && self.web.id.is_none()
            && !self.web.started()
            && !self.has_other_chat_connection()
            && self.web.pending.is_none()
            && !self.native.signing_in()
            && !self.native.connected()
    }
    pub fn choose_plan(&self) {
        if !self.plan_available() {
            return;
        }
        let Ok((host, accounts)) = Registry::edit(|r| {
            Ok((
                r.host.clone(),
                r.accounts
                    .iter()
                    .map(|a| (a.client.clone(), a.save))
                    .collect::<Vec<_>>(),
            ))
        }) else {
            self.ui
                .message("Could not open private ChatGPT registrations.", true);
            return;
        };
        let tx = self.active.tx.clone();
        let epoch = self.native.epoch;
        let serial = self.web.serial;
        let dialog = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .title("ChatGPT plan")
            .default_width(430)
            .resizable(false)
            .build();
        dialog.add_css_class("chat-management-dialog");
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 12);
        pane.set_margin_top(18);
        pane.set_margin_bottom(18);
        pane.set_margin_start(18);
        pane.set_margin_end(18);
        let heading = crate::ui::label("CHATGPT PLAN    /    LOCAL CHAT", "section");
        pane.append(&heading);
        let text = crate::ui::label(
            "Sign in at auth.openai.com, then close the browser. OpenAI receives chat text and attached files. Usage counts toward your ChatGPT plan and may use credits.\n\nPersonal history stays separate. Connecting clears offline copies. Draft autosave still applies.",
            "",
        );
        text.set_wrap(true);
        text.set_max_width_chars(46);
        pane.append(&text);
        let mut names = (1..=accounts.len())
            .map(|i| format!("ChatGPT registration {i}"))
            .collect::<Vec<_>>();
        names.push("Add a ChatGPT account".into());
        let picker =
            gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
        picker.set_visible(!accounts.is_empty());
        pane.append(&picker);
        let save = gtk::CheckButton::with_label("Save local chats on this computer");
        let choices = accounts.iter().map(|a| a.1).collect::<Vec<_>>();
        save.set_active(choices.first().copied().unwrap_or(false));
        let weak = save.downgrade();
        picker.connect_selected_notify(move |picker| {
            if let Some(button) = weak.upgrade() {
                button.set_active(
                    choices
                        .get(picker.selected() as usize)
                        .copied()
                        .unwrap_or(false),
                );
            }
        });
        pane.append(&save);
        let note = crate::ui::label(
            "Save completed messages as private, unencrypted files. Sign in here again to restore them. Off keeps this session in memory and leaves saved chats untouched.",
            "minor",
        );
        note.set_wrap(true);
        note.set_max_width_chars(47);
        note.add_css_class("plan-storage-note");
        pane.append(&note);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let cancel = gtk::Button::new();
        press::key(&cancel, &crate::ui::label("Cancel", "action"), Style::Key);
        let accept = gtk::Button::new();
        press::key(
            &accept,
            &crate::ui::label("Continue with ChatGPT", "action"),
            Style::Primary,
        );
        accept.set_hexpand(true);
        actions.append(&cancel);
        actions.append(&accept);
        pane.append(&actions);
        dialog.set_child(Some(&press::plate(&pane, &pane, Style::Paper)));
        let weak = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close()
            }
        });
        let weak = dialog.downgrade();
        accept.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close()
            }
            deliver(
                &tx,
                Reply::StartPlan(
                    epoch,
                    serial,
                    host.clone(),
                    accounts
                        .get(picker.selected() as usize)
                        .map(|a| a.0.clone()),
                    save.is_active(),
                ),
            )
        });
        dialog.present();
    }
    pub(super) fn start_plan(&mut self, host: String, client: Option<String>, save: bool) {
        if !self.plan_available() {
            return;
        }
        let Ok(login) = PlanLogin::begin(&host, client.as_deref()) else {
            self.ui.message("Could not prepare ChatGPT sign-in.", true);
            return;
        };
        if gio::AppInfo::launch_default_for_uri(login.url(), None::<&gio::AppLaunchContext>)
            .is_err()
        {
            self.ui.message("Could not open the sign-in page.", true);
            return;
        }
        self.native.close();
        let epoch = self.native.epoch;
        let active = Arc::new(AtomicBool::new(true));
        self.native.login = Some(active.clone());
        self.web.serial += 1;
        self.web.pending = Some(Action::Connect);
        self.tasks.sync_chat_controls = true;
        let tx = self.active.tx.clone();
        std::thread::spawn(move || {
            let pending = || active.load(Ordering::Acquire) && !tx.is_closed();
            let mut index = 0;
            let mut scope = None;
            let result = login
                .finish(pending, |id, sub| {
                    index = Registry::edit(|r| {
                        if r.host != host {
                            return Err(Error::Login);
                        }
                        let idx = r.bind(id, sub)?;
                        if let Some(sub) = sub {
                            scope = Some(history::scope(&host, id, sub));
                        }
                        Ok(idx)
                    })?;
                    Ok(())
                })
                .and_then(|transport| {
                    let scope = scope.ok_or(Error::Login)?;
                    if !pending() {
                        return Err(Error::Cancelled);
                    }
                    Registry::edit(|r| {
                        let binding = r.accounts.get_mut(index - 1).ok_or(Error::Login)?;
                        if r.host != host {
                            return Err(Error::Login);
                        }
                        binding.save = save;
                        Ok(())
                    })?;
                    let loaded = if save {
                        history::Loaded::open(&scope)
                    } else {
                        history::Loaded::temporary()
                    };
                    Ok(Direct {
                        transport: Arc::new(transport),
                        index,
                        loaded,
                        latest_model: None,
                        models: HashMap::new(),
                        parents: HashMap::new(),
                    })
                });
            if pending() {
                deliver(&tx, Reply::Plan(epoch, result))
            }
        });
    }
    pub(super) fn plan_ready(&mut self, result: Result<Direct, Error>) {
        self.native.login = None;
        self.web.pending = None;
        self.tasks.sync_chat_controls = true;
        match result {
            Ok(mut session) => {
                self.clear_chat_copies();
                let count = session.loaded.chats.len();
                let warning = session.loaded.warning;
                session.latest_model = session.loaded.chats.first().map(|c| c.model.clone());
                for chat in session.loaded.chats.drain(..) {
                    session.parents.insert(chat.id.clone(), chat.parent.clone());
                    session.models.insert(chat.id.clone(), chat.model.clone());
                    self.inbox.live.insert(chat.id.clone(), chat.row());
                }
                self.ui.history_search.local_changed();
                self.native.direct = Some(session);
                if let Some(note) = warning {
                    self.ui.message(note, true)
                } else if self.native.saving_history() {
                    self.ui.message(
                        &format!(
                            "Connected · {count} local chats restored. You can close the browser."
                        ),
                        false,
                    );
                } else {
                    self.ui.message(
                        "Connected · Temporary chats. You can close the browser.",
                        false,
                    );
                }
                if Registry::edit(|r| Ok(!std::mem::replace(&mut r.welcomed, true))).unwrap_or(true)
                {
                    gtk::AlertDialog::builder().message("You’re using your ChatGPT plan").detail("Manage plan usage and credit limits in ChatGPT settings. Each message sends this chat’s text and any files you attach to that message.").buttons(["Got it"]).build().show(Some(&self.ui.window));
                }
            }
            Err(e) => self.ui.message(&e.to_string(), true),
        }
    }
    pub fn sync_plan(&self) {
        let Some(plan) = &self.native.direct else {
            self.ui.plan_model.set_visible(false);
            self.ui.plan_model.set_model(gtk::gio::ListModel::NONE);
            self.ui.plan_model.set_tooltip_text(None);
            return;
        };
        let picker = &self.ui.plan_model;
        if picker.model().is_none() {
            let names = plan
                .transport
                .models()
                .iter()
                .map(|(_, n)| n.as_str())
                .collect::<Vec<_>>();
            picker.set_model(Some(&gtk::StringList::new(&names)));
            self.select_plan_model();
        }
        picker.set_tooltip_text(Some(&format!(
            "ChatGPT registration {} · Model for this local chat",
            plan.index
        )));
        picker.set_sensitive(self.web.pending.is_none());
        picker.set_visible(true);
    }
    pub(super) fn select_plan_model(&self) {
        let Some(plan) = &self.native.direct else {
            return;
        };
        let model = self
            .web
            .id
            .as_ref()
            .and_then(|id| plan.models.get(id))
            .or(plan.latest_model.as_ref());
        let index = model.and_then(|m| plan.transport.models().iter().position(|(id, _)| id == m));
        self.ui.plan_model.set_selected(index.unwrap_or(0) as u32);
    }
    pub fn ask_remove_local(&self) {
        if self.native.sending() || self.web.pending.is_some() {
            return;
        }
        let (Some(d), Some(id)) = (&self.native.direct, self.web.id.clone()) else {
            return;
        };
        let Some(parent) = d.parents.get(&id).cloned() else {
            return;
        };
        let tx = self.active.tx.clone();
        let epoch = self.native.epoch;
        let dialog=gtk::AlertDialog::builder()
            .message("Delete this local chat?")
            .detail("Remove the conversation from Recent and this registration’s local history. Your unsent draft stays in the composer. This can’t be undone.")
            .buttons(["Cancel","Delete"]).cancel_button(0).default_button(0).build();
        dialog.choose(Some(&self.ui.window), gio::Cancellable::NONE, move |r| {
            if matches!(r, Ok(1)) {
                deliver(&tx, Reply::RemoveLocal(epoch, id, parent))
            }
        });
    }
    pub(super) fn remove_local(&mut self, id: &str, parent: &str) {
        if self.native.sending() || self.web.pending.is_some() || self.web.id.as_deref() != Some(id)
        {
            return;
        }
        let Some(d) = self.native.direct.as_mut() else {
            return;
        };
        if d.parents.get(id).is_none_or(|p| p != parent) {
            return;
        }
        if d.loaded
            .storage
            .as_mut()
            .is_some_and(|s| s.remove(id).is_none())
        {
            self.ui.message(
                "Could not verify or remove the saved copy. Chat kept.",
                true,
            );
            return;
        }
        d.parents.remove(id);
        d.models.remove(id);
        self.active.receipts.alerts.forget_web(id);
        self.inbox.live.remove(id);
        self.ui.history_search.local_changed();
        self.web.clear();
        self.ui.recall.reset();
        self.active.log.reset();
        self.ui.title.set_text("New chat");
        self.ui.set_expanded(false);
        self.ui.show_chat(false);
        self.render_list();
        self.ui.message("Deleted local chat.", false);
        self.ui.prompt.grab_focus();
    }
    pub(super) fn plan_history(&self, id: &str) -> Option<Vec<Message>> {
        let parent = self.native.direct.as_ref()?.parents.get(id)?;
        if self.web.parent.as_ref() != Some(parent) {
            return None;
        }
        let rows = self.inbox.live.get(id)?.get("messages")?.as_array()?;
        if rows.is_empty() {
            return None;
        }
        Some(
            rows.iter()
                .enumerate()
                .map(|(i, m)| Message {
                    id: if i + 1 == rows.len() {
                        parent.clone()
                    } else {
                        i.to_string()
                    },
                    role: string(&m["role"]).into(),
                    text: string(&m["text"]).into(),
                })
                .collect(),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_bindings_reject_changed_identity() {
        let mut registry = Registry::default();
        assert_eq!(registry.bind("one", None), Ok(1));
        assert_eq!(registry.bind("one", Some("sample")), Ok(1));
        assert_eq!(registry.bind("one", Some("other")), Err(Error::Login));
        assert_eq!(registry.bind("two", Some("other")), Ok(2));
        assert_eq!(registry.bind("one", Some("sample")), Ok(1));
        assert!(!serde_json::to_string(&registry).unwrap().contains("sample"));
    }
}
