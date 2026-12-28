//! A tab owns its selection until the login changes. The registry only owns
//! the default for new chats, independently of local message storage.
use super::*;
use crate::ui;
use native_chat::plan::Model;
use std::rc::Rc;

fn title(id: &str) -> String {
    let mut name = id.replace('_', " ");
    if let Some(first) = name.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    name
}
fn resolve(models: &[Model], requested: Option<&Preference>) -> Option<Preference> {
    if let Some(p) = requested
        && let Some(m) = models.iter().find(|m| m.slug == p.model)
    {
        return Some(Preference {
            model: p.model.clone(),
            effort: p.effort.clone().filter(|e| m.supports(e)),
        });
    }
    Some(Preference {
        model: models.first()?.slug.clone(),
        effort: None,
    })
}

impl Client {
    pub fn plan_selection(&self) -> Option<Preference> {
        let d = self.native.direct.as_ref()?;
        let mut current = self.web.plan_choice.borrow_mut();
        if let Some((epoch, p)) = &*current
            && *epoch == self.native.epoch
        {
            return Some(p.clone());
        }
        let requested = self
            .web
            .id
            .as_ref()
            .and_then(|id| d.models.get(id))
            .or(d.preferred.as_ref());
        let p = resolve(d.transport.models(), requested)?;
        *current = Some((self.native.epoch, p.clone()));
        Some(p)
    }
    fn can_customize(&self) -> bool {
        self.web.active && self.web.pending.is_none() && (self.web.id.is_none() || self.web.loaded)
    }
    pub fn sync_plan(&self) {
        let button = &self.ui.plan_model;
        self.ui.profile.set_visible(self.native.using_plan());
        self.ui.profile.set_sensitive(self.web.pending.is_none());
        let enabled = self
            .native
            .direct
            .as_ref()
            .is_some_and(|p| p.profile.uses_memory());
        self.ui
            .profile_caption
            .set_text(if enabled { "Memory on" } else { "Profile" });
        self.ui.profile.set_tooltip_text(Some(if enabled {
            "Profile · Memory is included in messages. Edit local memory and instructions."
        } else {
            "Profile · Edit local memory and reply instructions for this plan login."
        }));
        let (Some(d), Some(p)) = (
            &self.native.direct,
            self.web.active.then(|| self.plan_selection()).flatten(),
        ) else {
            button.set_visible(false);
            button.set_tooltip_text(None);
            self.ui.plan_caption.set_text("Model");
            return;
        };
        let Some(m) = d.transport.models().iter().find(|m| m.slug == p.model) else {
            return;
        };
        let caption = p
            .effort
            .as_deref()
            .map_or_else(|| m.name.clone(), |e| format!("{} · {}", m.name, title(e)));
        if self.ui.plan_caption.text() != caption.as_str() {
            self.ui.plan_caption.set_text(&caption)
        }
        button.set_tooltip_text(Some(&format!(
            "{} · {}\nModel and reasoning for ChatGPT registration {}",
            m.name,
            p.effort
                .as_deref()
                .map(title)
                .unwrap_or_else(|| "Model default".into()),
            d.index
        )));
        button.set_sensitive(self.can_customize());
        button.set_visible(true);
    }
    pub fn apply_plan_model(&mut self, choice: Preference, save: bool) {
        if !self.can_customize() {
            return;
        }
        let Some(d) = self.native.direct.as_mut() else {
            return;
        };
        if resolve(d.transport.models(), Some(&choice)).as_ref() != Some(&choice) {
            return;
        }
        self.web
            .plan_choice
            .replace(Some((self.native.epoch, choice.clone())));
        if let Some(id) = &self.web.id
            && let Some(parent) = d.parents.get(id)
        {
            d.models.insert(id.clone(), choice.clone());
            if let Some(storage) = &mut d.loaded.storage
                && let Some(row) = self.inbox.live.get(id)
                && storage.save(id, parent, &choice, row).is_none()
            {
                self.ui.message(history::UNSAVED, true);
            }
        }
        if save {
            d.preferred = Some(choice.clone());
            if Registry::edit(|r| {
                let binding = r
                    .accounts
                    .get_mut(d.index - 1)
                    .filter(|b| b.client == d.registration)
                    .ok_or(Error::Login)?;
                binding.preferred = Some(choice);
                Ok(())
            })
            .is_err()
            {
                self.ui.message(
                    "Model selected. Could not save the default for future sessions.",
                    true,
                );
            }
        }
        self.web_sync();
        self.ui.prompt.grab_focus();
    }

    pub fn choose_plan_model(&self) {
        if !self.can_customize() {
            return;
        }
        let (Some(d), Some(p)) = (&self.native.direct, self.plan_selection()) else {
            return;
        };
        let models = Rc::new(d.transport.models().to_vec());
        let dialog = gtk::Window::builder()
            .transient_for(&self.ui.window)
            .modal(true)
            .destroy_with_parent(true)
            .title("Model and reasoning")
            .default_width(430)
            .resizable(false)
            .build();
        dialog.add_css_class("chat-management-dialog");
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 10);
        pane.set_margin_top(18);
        pane.set_margin_bottom(18);
        pane.set_margin_start(18);
        pane.set_margin_end(18);
        pane.append(&ui::label("CHATGPT PLAN    /    MODEL", "section"));
        let names = models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>();
        let model = ui::searchable_menu(&names, "ChatGPT model");
        model.set_selected(models.iter().position(|m| m.slug == p.model).unwrap_or(0) as u32);
        pane.append(&press::plate(&model, &model, Style::Field));
        pane.append(&ui::label("REASONING", "section"));
        let effort = ui::searchable_menu(&[], "Reasoning effort");
        pane.append(&press::plate(&effort, &effort, Style::Field));
        let note = ui::label("", "minor");
        note.set_wrap(true);
        note.set_max_width_chars(43);
        note.set_lines(3);
        note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        note.add_css_class("plan-storage-note");
        pane.append(&note);
        let persist = gtk::CheckButton::with_label("Use for new chats");
        persist.set_active(self.web.id.is_none());
        persist.set_tooltip_text(Some(
            "Remember this choice for this ChatGPT registration even when local history is off.",
        ));
        pane.append(&persist);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let cancel = gtk::Button::new();
        let accept = gtk::Button::new();
        press::key(&cancel, &ui::label("Cancel", "action"), Style::Key);
        press::key(&accept, &ui::label("Apply", "action"), Style::Primary);
        accept.set_hexpand(true);
        row.append(&cancel);
        row.append(&accept);
        pane.append(&row);
        dialog.set_child(Some(&press::plate(&pane, &pane, Style::Paper)));
        let catalog = models.clone();
        let weak_model = model.downgrade();
        let explain = move |e: &gtk::DropDown| {
            let Some(selector) = weak_model.upgrade() else {
                return;
            };
            let Some(m) = catalog.get(selector.selected() as usize) else {
                return;
            };
            let text = if m.efforts.is_empty() {
                "This model offers no adjustable reasoning levels."
            } else if let Some(level) = e
                .selected()
                .checked_sub(1)
                .and_then(|i| m.efforts.get(i as usize))
            {
                if level.description.is_empty() {
                    "Use this reasoning level for the next message."
                } else {
                    level.description.as_str()
                }
            } else {
                "Let the model choose its default reasoning level."
            };
            note.set_text(text);
            note.set_tooltip_text(Some(text));
        };
        effort.connect_selected_notify(explain.clone());
        let catalog = models.clone();
        let picker = effort.clone();
        let update = move |selector: &gtk::DropDown| {
            let Some(m) = catalog.get(selector.selected() as usize) else {
                return;
            };
            let labels = gtk::StringList::new(&[]);
            labels.append(&m.default.as_deref().map_or_else(
                || "Model default".into(),
                |e| format!("Model default · {}", title(e)),
            ));
            let mut selected = 0;
            for (i, level) in m.efforts.iter().enumerate() {
                labels.append(&title(&level.id));
                if m.slug == p.model && p.effort.as_ref() == Some(&level.id) {
                    selected = i as u32 + 1
                }
            }
            picker.set_model(Some(&labels));
            picker.set_sensitive(!m.efforts.is_empty());
            picker.set_selected(selected);
            explain(&picker);
        };
        update(&model);
        model.connect_selected_notify(update);
        let weak = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
        let (epoch, serial, tx) = (self.native.epoch, self.web.serial, self.active.tx.clone());
        let weak = dialog.downgrade();
        accept.connect_clicked(move |_| {
            let Some(m) = models.get(model.selected() as usize) else {
                return;
            };
            let level = effort
                .selected()
                .checked_sub(1)
                .and_then(|i| m.efforts.get(i as usize))
                .map(|l| l.id.clone());
            let choice = Preference {
                model: m.slug.clone(),
                effort: level,
            };
            if let Some(w) = weak.upgrade() {
                w.close();
                deliver(
                    &tx,
                    Reply::ApplyModel(epoch, serial, choice, persist.is_active()),
                );
            }
        });
        dialog.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retired_models_and_levels_do_not_override_the_service() {
        let catalog = [Model {
            slug: "new".into(),
            name: "New".into(),
            efforts: vec![],
            default: None,
        }];
        for requested in ["old", "new"] {
            let p = Preference {
                model: requested.into(),
                effort: Some("high".into()),
            };
            assert_eq!(
                resolve(&catalog, Some(&p)),
                Some(Preference {
                    model: "new".into(),
                    effort: None
                })
            );
        }
    }
}
