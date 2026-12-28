//! ChatGPT plan access. The default login lasts for the current process.
mod picker;
pub(super) mod profile;
mod vault;
use super::*;
use crate::{
    file_lock::{FileLock, read_private},
    press::{self, Style},
};
use native_chat::plan::{Plan, PlanLogin};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use vault::Vault;

#[derive(Default, Serialize, Deserialize)]
struct Registry {
    host: String,
    accounts: Vec<Binding>,
    welcomed: bool,
    // Legacy profiles with one unambiguous remembered login can resume.
    // An explicitly empty value means the user signed out.
    #[serde(default)]
    auto_slot: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Binding {
    client: String,
    subject: Option<String>,
    #[serde(default)]
    save: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preferred: Option<Preference>,
}

fn digest(value: &str) -> Result<String, Error> {
    glib::compute_checksum_for_data(glib::ChecksumType::Sha256, value.as_bytes())
        .map(|s| s.to_string())
        .ok_or(Error::Login)
}
pub struct Choice {
    host: String,
    client: Option<String>,
    save: bool,
    mode: Mode,
}
enum Mode {
    Login(bool),
    Resume(String),
    Forget(String),
}
impl Registry {
    fn automatic(&self) -> Option<Choice> {
        let mut saved = self
            .accounts
            .iter()
            .filter(|a| a.subject.is_some() && a.slot.is_some());
        let a = match &self.auto_slot {
            Some(id) if !id.is_empty() => saved.find(|a| a.slot.as_ref() == Some(id))?,
            Some(_) => return None,
            None => {
                let a = saved.next()?;
                if saved.next().is_some() {
                    return None;
                }
                a
            }
        };
        let slot = a.slot.clone()?;
        if !glib::uuid_string_is_valid(&slot) {
            return None;
        }
        Some(Choice {
            host: self.host.clone(),
            client: Some(a.client.clone()),
            save: a.save,
            mode: Mode::Resume(slot),
        })
    }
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
                    slot: None,
                    preferred: None,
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
    pub models: HashMap<String, Preference>,
    preferred: Option<Preference>,
    registration: String,
    pub(super) loaded: history::Loaded,
    resumed: bool,
    pub profile: profile::Profile,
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
impl Direct {
    pub(super) fn stop_auto_connect(&self) {
        let _ = Registry::edit(|r| {
            if r.automatic().and_then(|c| c.client).as_ref() == Some(&self.registration) {
                r.auto_slot = Some(String::new());
            }
            Ok(())
        });
    }
}
impl Client {
    // Restore the account globally. No GTK page owns this request, and the
    // foreground Codex draft and tab can change during keyring access.
    pub fn restore_saved_plan(&mut self) {
        if registered() || self.native.connected() || self.native.signing_in() {
            return;
        }
        let path = glib::user_config_dir().join("codex-native/chat-plan/registrations.json");
        let Ok(Some(bytes)) = read_private(&path, 64 * 1024) else {
            return;
        };
        let Ok(data) = serde_json::from_slice::<Registry>(&bytes) else {
            return;
        };
        let Some(Choice {
            host,
            client,
            save,
            mode: Mode::Resume(slot),
        }) = data.automatic()
        else {
            return;
        };
        let tx = self.active.tx.clone();
        let epoch = self.native.epoch;
        let active = Arc::new(AtomicBool::new(true));
        self.native.login = Some(active.clone());
        std::thread::spawn(move || {
            let pending = || active.load(Ordering::Acquire) && !tx.is_closed();
            let result = connect(
                &host,
                client.as_deref(),
                Mode::Resume(slot),
                None,
                save,
                pending,
            );
            if pending() {
                emit(
                    &tx,
                    Event::PlanRestored(Box::new(Reply::Restored(epoch, Box::new(result)))),
                )
            }
        });
    }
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
                    .map(|a| (a.client.clone(), a.save, a.slot.clone()))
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
            "Sign in at auth.openai.com, then close the browser. OpenAI receives chat text and attached files. Usage counts toward your ChatGPT plan and may use credits.\n\nDirect model access with a local profile. Website history and memory stay separate. Connecting clears offline copies.",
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
        pane.append(&save);
        let remember = gtk::CheckButton::with_label("Reconnect on startup with the Linux keyring");
        if !["/usr/bin/secret-tool", "/usr/bin/timeout"]
            .iter()
            .all(|p| std::path::Path::new(p).is_file())
        {
            remember.set_sensitive(false);
            remember.set_tooltip_text(Some(
                "Install secret-tool and GNU timeout to enable Linux keyring storage.",
            ));
        }
        pane.append(&remember);
        let note = crate::ui::label(
            "Local history saves unencrypted messages. A saved login reconnects automatically. Sign out to remove it.",
            "minor",
        );
        note.set_wrap(true);
        note.set_max_width_chars(47);
        note.add_css_class("plan-storage-note");
        pane.append(&note);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let cancel = gtk::Button::new();
        press::key(&cancel, &crate::ui::label("Cancel", "action"), Style::Key);
        let forget = gtk::Button::new();
        press::key(
            &forget,
            &crate::ui::label("Sign out", "action"),
            Style::Danger,
        );
        forget.set_tooltip_text(Some(
            "Revoke the selected login and remove it from this computer. Saved chats stay on disk.",
        ));
        let accept = gtk::Button::new();
        let caption = crate::ui::label("Continue with ChatGPT", "action");
        press::key(&accept, &caption, Style::Primary);
        accept.set_hexpand(true);
        actions.append(&cancel);
        actions.append(&forget);
        actions.append(&accept);
        pane.append(&actions);
        dialog.set_child(Some(&press::plate(&pane, &pane, Style::Paper)));
        let weak = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close()
            }
        });
        let initial = text.text();
        let explanation = text.downgrade();
        let options = accounts
            .iter()
            .map(|(_, save, slot)| (*save, slot.is_some()))
            .collect::<Vec<_>>();
        let controls = (
            save.downgrade(),
            remember.downgrade(),
            forget.downgrade(),
            caption.downgrade(),
        );
        let update = move |p: &gtk::DropDown| {
            let (persist, stored) = options
                .get(p.selected() as usize)
                .copied()
                .unwrap_or_default();
            if let Some(label) = explanation.upgrade() {
                label.set_text(if stored {
                    "Resume from the Linux keyring without opening a browser. OpenAI receives chat text and attached files. Usage counts toward your ChatGPT plan and may use credits.\n\nDirect model access with a local profile. Website history and memory stay separate. Connecting clears offline copies."
                }else{&initial})
            }
            if let Some(b) = controls.0.upgrade() {
                b.set_active(persist)
            }
            if let Some(b) = controls.1.upgrade() {
                b.set_visible(!stored);
                b.set_active(false)
            }
            if let Some(b) = controls.2.upgrade() {
                b.set_visible(stored)
            }
            if let Some(b) = controls.3.upgrade() {
                b.set_text(if stored {
                    "Use saved login"
                } else {
                    "Continue with ChatGPT"
                })
            }
        };
        update(&picker);
        picker.connect_selected_notify(update);
        let weak = dialog.downgrade();
        let choose = std::rc::Rc::new(move |remove: bool| {
            let Some(dialog) = weak.upgrade() else { return };
            let account = accounts.get(picker.selected() as usize);
            let mode = match (remove, account.and_then(|a| a.2.clone())) {
                (true, None) => return,
                (true, Some(slot)) => Mode::Forget(slot),
                (false, Some(slot)) => Mode::Resume(slot),
                (false, None) => Mode::Login(remember.is_active()),
            };
            let choice = Choice {
                host: host.clone(),
                client: account.map(|a| a.0.clone()),
                save: save.is_active(),
                mode,
            };
            dialog.close();
            deliver(&tx, Reply::StartPlan(epoch, serial, Box::new(choice)))
        });
        let clear = choose.clone();
        forget.connect_clicked(move |_| clear(true));
        accept.connect_clicked(move |_| choose(false));
        dialog.present();
    }
    pub(super) fn start_plan(&mut self, choice: Choice) {
        if !self.plan_available() {
            return;
        }
        let Choice {
            host,
            client,
            save,
            mode,
        } = choice;
        let login = if matches!(mode, Mode::Login(_)) {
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
            self.ui.message("Complete sign-in in your browser.", false);
            Some(login)
        } else {
            self.ui.message("Checking your Linux keyring…", false);
            None
        };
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
            if let Mode::Forget(slot) = mode {
                let result = forget_saved(&host, client.as_deref().unwrap_or(""), &slot);
                deliver(&tx, Reply::Forgotten(epoch, result));
                return;
            }
            let result = connect(&host, client.as_deref(), mode, login, save, pending);
            if pending() {
                deliver(&tx, Reply::Plan(epoch, Box::new(result)))
            }
        });
    }
    pub(super) fn plan_ready(&mut self, result: Result<Direct, Error>, automatic: bool) {
        self.native.login = None;
        if !automatic {
            self.web.pending = None;
        }
        self.tasks.sync_chat_controls = true;
        match result {
            Ok(mut session) => {
                self.clear_chat_copies();
                let count = session.loaded.chats.len();
                let warning = session.loaded.warning;
                let resumed = session.resumed;
                for chat in session.loaded.chats.drain(..) {
                    session.parents.insert(chat.id.clone(), chat.parent.clone());
                    session.models.insert(
                        chat.id.clone(),
                        Preference {
                            model: chat.model.clone(),
                            effort: chat.effort.clone(),
                        },
                    );
                    self.inbox.live.insert(chat.id.clone(), chat.row());
                }
                self.ui.history_search.local_changed();
                self.native.direct = Some(session);
                if automatic && !self.web.active {
                    return;
                }
                if let Some(note) = warning {
                    self.ui.message(note, true)
                } else if resumed {
                    self.ui.message(
                        &format!("Connected with saved login · {count} local chats restored."),
                        false,
                    );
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
                if !automatic
                    && Registry::edit(|r| Ok(!std::mem::replace(&mut r.welcomed, true)))
                        .unwrap_or(true)
                {
                    gtk::AlertDialog::builder().message("You’re using your ChatGPT plan").detail("Manage plan usage and credit limits in ChatGPT settings. Each message sends this chat’s text and any files you attach to that message.").buttons(["Got it"]).build().show(Some(&self.ui.window));
                }
            }
            Err(_) if automatic && !self.web.active => (),
            Err(e) => self.ui.message(&e.to_string(), true),
        }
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
fn check_saved(host: &str, client: &str, subject: &str, slot: &str) -> Result<usize, Error> {
    Registry::edit(|r| {
        let index = r
            .accounts
            .iter()
            .position(|a| a.client == client)
            .ok_or(Error::Login)?;
        let a = &r.accounts[index];
        if r.host != host
            || a.subject.as_deref() != Some(&digest(subject)?)
            || a.slot.as_deref() != Some(slot)
        {
            return Err(Error::Login);
        }
        Ok(index + 1)
    })
}
fn forget_saved(host: &str, client: &str, slot: &str) -> Result<(), Error> {
    let vault = Vault::acquire(host, client, Some(slot))?;
    let result = Plan::forget(client, Box::new(vault), |sub| {
        check_saved(host, client, sub, slot).map(drop)
    });
    if result.is_err() {
        // If the item is missing or inaccessible, permit a fresh browser sign-in.
        Registry::edit(|r| {
            if r.host == host
                && let Some(a) = r
                    .accounts
                    .iter_mut()
                    .find(|a| a.client == client && a.slot.as_deref() == Some(slot))
            {
                a.slot = None;
            }
            Ok(())
        })?;
    }
    result
}
fn connect(
    host: &str,
    client: Option<&str>,
    mode: Mode,
    login: Option<PlanLogin>,
    save: bool,
    pending: impl Fn() -> bool,
) -> Result<Direct, Error> {
    let mut scope = None;
    let mut index = 0;
    let resumed = matches!(mode, Mode::Resume(_));
    let transport = match mode {
        Mode::Login(remember) => {
            let mut issued = String::new();
            let mut plan = login.ok_or(Error::Login)?.finish(&pending, |id, sub| {
                issued = id.to_string();
                index = Registry::edit(|r| {
                    if r.host != host {
                        return Err(Error::Login);
                    }
                    let i = r.bind(id, sub)?;
                    if r.accounts[i - 1].slot.is_some() {
                        return Err(Error::Busy);
                    }
                    if let Some(sub) = sub {
                        scope = Some(history::scope(host, id, sub));
                    }
                    Ok(i)
                })?;
                Ok(())
            })?;
            if remember && pending() {
                let vault = Vault::acquire(host, &issued, None)?;
                if let Err(e) = plan.remember(Box::new(vault)) {
                    let _ = plan.sign_out();
                    return Err(e);
                }
                if !pending() {
                    let _ = plan.sign_out();
                    return Err(Error::Cancelled);
                }
            }
            plan
        }
        Mode::Resume(slot) => {
            let client = client.ok_or(Error::Login)?;
            let vault = Vault::acquire(host, client, Some(&slot))?;
            Plan::resume(
                client,
                Box::new(vault),
                |sub| {
                    index = check_saved(host, client, sub, &slot)?;
                    scope = Some(history::scope(host, client, sub));
                    Ok(())
                },
                &pending,
            )?
        }
        Mode::Forget(_) => return Err(Error::Login),
    };
    let scope = scope.ok_or(Error::Login)?;
    if !pending() {
        return Err(Error::Cancelled);
    }
    let (registration, preferred) = Registry::edit(|r| {
        if r.host != host {
            return Err(Error::Login);
        }
        let binding = r.accounts.get_mut(index - 1).ok_or(Error::Login)?;
        if client.is_some_and(|id| id != binding.client) {
            return Err(Error::Login);
        }
        binding.save = save;
        r.auto_slot = Some(binding.slot.clone().unwrap_or_default());
        Ok((binding.client.clone(), binding.preferred.clone()))
    })?;
    let loaded = if save {
        history::Loaded::open(&scope)
    } else {
        history::Loaded::temporary()
    };
    Ok(Direct {
        transport: Arc::new(transport),
        profile: profile::Profile::load(&scope),
        index,
        loaded,
        resumed,
        registration,
        preferred,
        models: HashMap::new(),
        parents: HashMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_registrations_do_not_opt_into_renewal() {
        let reg: Binding =
            serde_json::from_value(json!({"client":"one","subject":"hash","save":true})).unwrap();
        assert!(reg.save && reg.slot.is_none());
        assert!(serde_json::to_value(reg).unwrap().get("slot").is_none());
    }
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
