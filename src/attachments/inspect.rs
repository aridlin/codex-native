//! Inspect only what a draft will send. Re-reading a changed path stages a
//! candidate first, since a local reference may now contain inline data.
use super::*;
use crate::{
    explorer::Selection,
    icons,
    press::{self, Style},
    ui,
};
use gtk::Orientation::{Horizontal as H, Vertical as V};

fn replace(files: &mut [File], i: usize, next: File) -> Result<(), &'static str> {
    let old = files.get(i).ok_or("Attachment no longer present.")?;
    let delivery_change = old.version.is_some()
        && old.version == next.version
        && document::supported(&old.path)
        && matches!(
            (&old.payload, &next.payload),
            (Payload::Local, Payload::Extracted(..))
                | (Payload::Extracted(..), Payload::Local)
                | (Payload::Extracted(..), Payload::Extracted(..))
        );
    let valid = if let Payload::Recover(kind) = &old.payload {
        old.version.is_some() && old.version == next.version && kind.matches(&next)
    } else if old.stale {
        // A reload cannot opt in to sharing text from a different version.
        !matches!(next.payload, Payload::Extracted(..))
    } else {
        delivery_change
    };
    if !valid || old.path != next.path || next.stale || !next.current() {
        return Err("File changed again. Close and inspect the attachment again.");
    }
    if files.iter().map(|f| f.size).sum::<u64>() - old.size + next.size > MAX_TOTAL {
        return Err("This update would exceed the 40 MiB attachment limit.");
    }
    files[i] = next;
    Ok(())
}

pub(super) fn read_bytes(path: &Path, expected: &Version) -> Option<Vec<u8>> {
    let (_, mut reader) = Selection::for_path(path).ok()?.open().ok()?;
    if expected.2 > MAX_IMAGE || &Version::from(&reader.metadata().ok()?) != expected {
        return None;
    }
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(MAX_IMAGE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 == expected.2 && &Version::from(&reader.metadata().ok()?) == expected)
        .then_some(bytes)
}

impl File {
    fn image_view(&self, parent: &gtk::Box) {
        let local = self.version.clone().map(|v| (PathBuf::from(&self.path), v));
        let paste = match &self.payload {
            Payload::Paste(uri) => Some(uri.clone()),
            _ => None,
        };
        let status = ui::label("Reading image…", "minor");
        // Reserve room while decoding so first layout includes the preview.
        status.set_height_request(214);
        parent.append(&status);
        let weak = parent.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let job = gio::spawn_blocking(move || {
                let bytes = if let Some((path, version)) = local {
                    read_bytes(&path, &version)?
                } else {
                    glib::base64_decode(paste?.strip_prefix("data:image/png;base64,")?)
                };
                crate::transcript::thumbnail(&bytes)
            });
            let texture = job.await.ok().flatten();
            let Some(parent) = weak.upgrade() else { return };
            let Some(texture) = texture else {
                status.set_text("Preview unavailable. Check the image or reattach it.");
                return;
            };
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_can_shrink(true);
            picture.set_height_request(214);
            picture.set_content_fit(gtk::ContentFit::Contain);
            picture.set_vexpand(true);
            parent.remove(&status);
            parent.append(&picture);
        });
    }

    fn details(&self) -> gtk::Box {
        let body = gtk::Box::new(V, 8);
        let name = ui::short(&self.name);
        name.add_css_class("title");
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_tooltip_text(Some(&self.name));
        let line = gtk::Box::new(H, 8);
        line.append(&name);
        let extracted = matches!(self.payload, Payload::Extracted(..));
        if extracted {
            line.append(&ui::label(&format!("{} bytes of text", self.size), "minor"));
        } else if self.version.is_some() || self.size > 0 {
            let bytes = self.version.as_ref().map_or(self.size, |v| v.2);
            let size = glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS);
            line.append(&ui::label(&size, "minor"));
        }
        body.append(&line);
        if !self.path.is_empty() && !extracted {
            let path = ui::short(&self.path);
            path.add_css_class("minor");
            path.set_selectable(true);
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            path.set_tooltip_text(Some(&self.path));
            body.append(&path);
        }
        match &self.payload {
            Payload::Text(text) | Payload::Extracted(text, _) if !text.is_empty() => {
                let view = gtk::TextView::builder()
                    .editable(false)
                    .wrap_mode(gtk::WrapMode::WordChar)
                    .monospace(true)
                    .build();
                view.add_css_class("file-contents");
                view.buffer().set_text(text);
                let scroll = gtk::ScrolledWindow::builder()
                    .child(&view)
                    .vexpand(true)
                    .min_content_height(if extracted { 210 } else { 162 })
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .build();
                body.append(&scroll);
            }
            Payload::Text(_) => body.append(&ui::label("Empty file", "minor")),
            Payload::Paste(_) | Payload::Image if !self.stale => self.image_view(&body),
            _ => {}
        }
        body
    }

    fn delivery(&self) -> &'static str {
        match self.payload {
            Payload::Text(_) => "Sends the filename and text with your message.",
            Payload::Extracted(_, ref pages) if pages.selection().is_some() => {
                "Sends this excerpt, page numbers and filename. Images and layout are omitted."
            }
            Payload::Extracted(..) => {
                "Sends only this text and the filename. Images and layout are omitted."
            }
            Payload::Local if document::supported(&self.path) => {
                "Path only. Extract up to 64 KiB of text locally to review before attaching."
            }
            Payload::Local => "Sends only the path. Reading the file requires local access.",
            Payload::Image => "Sends the selected image from disk.",
            Payload::Paste(_) => "Sends this clipboard image as a PNG.",
            Payload::App => "Mentions this connected app.",
            Payload::Skill => "Requests this installed skill.",
            Payload::Recover(_) => "Check the original file and review it before sending.",
        }
    }
}

impl Draft {
    pub(super) fn inspect(self: &Rc<Self>, i: usize) {
        let Some(parent) = self.strip.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let changed = {
            let mut list = self.files.borrow_mut();
            let Some(f) = list.get_mut(i) else { return };
            let changed = !f.stale && !f.current();
            f.stale |= changed;
            changed
        };
        if changed {
            self.render()
        }
        let win = gtk::Window::builder()
            .title("Inspect attachment")
            .modal(true)
            .transient_for(&parent)
            .destroy_with_parent(true)
            .default_width(540)
            .build();
        win.add_css_class("chat-management-dialog");
        self.inspector.set(Some(&win));
        let keys = gtk::EventControllerKey::new();
        let weak = win.downgrade();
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
        self.sheet(&win, i, None, None);
        win.present();
    }

    fn sheet(
        self: &Rc<Self>,
        win: &gtk::Window,
        i: usize,
        candidate: Option<File>,
        edit_pages: Option<String>,
    ) {
        let files = self.files.borrow();
        let Some(original) = files.get(i) else { return };
        // Keep the approved selection in the draft during editing and review.
        // Esc or closing this dialog discards only the proposed change.
        let source = edit_pages.as_ref().map(|_| original.path_only());
        let file = candidate.as_ref().or(source.as_ref()).unwrap_or(original);
        let body = gtk::Box::new(V, 9);
        body.add_css_class("file-inspect");
        let head = gtk::Box::new(H, 8);
        let extracted = matches!(file.payload, Payload::Extracted(..));
        let recovery = match &original.payload {
            Payload::Recover(kind) => original.version.clone().map(|v| (v, kind.clone())),
            _ => None,
        };
        let title = if candidate.is_some() && extracted {
            "REVIEW DOCUMENT"
        } else if recovery.is_some() {
            "REVIEW SAVED FILE"
        } else if candidate.is_some() {
            "REVIEW UPDATE"
        } else {
            "ATTACHMENT"
        };
        let web = self.web.get();
        let title = ui::label(
            &format!("{title}   /   {}", if web { "UPLOAD" } else { file.kind() }),
            "section",
        );
        title.set_hexpand(true);
        head.append(&title);
        let close = icons::button("window-close-symbolic");
        close.set_tooltip_text(Some("Close · Esc"));
        let weak = win.downgrade();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
        head.append(&close);
        body.append(&head);

        let details = file.details();
        details.add_css_class("file-details");
        body.append(&press::plate(&details, &details, Style::Panel));
        let owner = self.epoch.get();
        let mut pages = None;
        if !web && !file.stale && document::pdf(&file.path) {
            let controls = gtk::Box::new(H, 10);
            if let Payload::Extracted(_, selection) = &file.payload {
                let selected = selection.selection().unwrap_or_default();
                let description = if selected.is_empty() {
                    "All pages".to_owned()
                } else {
                    format!("Pages  {selected}")
                };
                let summary = ui::short(&description);
                summary.add_css_class("section");
                summary.set_tooltip_text(Some(&description));
                controls.append(&summary);
                let edit = gtk::Button::with_label("Edit pages");
                edit.add_css_class("page-edit");
                let weak = Rc::downgrade(self);
                let window = win.downgrade();
                edit.connect_clicked(move |b| {
                    if let Some(d) = weak
                        .upgrade()
                        .filter(|d| d.enabled.get() && d.epoch.get() == owner && b.is_mapped())
                        && let Some(w) = window.upgrade()
                    {
                        d.sheet(&w, i, None, Some(selected.clone()));
                    }
                });
                controls.append(&edit);
                body.append(&controls);
            } else if candidate.is_none() && matches!(file.payload, Payload::Local) {
                let label = ui::label("_Pages", "section");
                label.set_use_underline(true);
                let entry = gtk::Entry::builder()
                    .placeholder_text("All pages   ·   e.g. 2-4, 7")
                    .text(edit_pages.as_deref().unwrap_or_default())
                    .hexpand(true)
                    .build();
                label.set_mnemonic_widget(Some(&entry));
                entry.set_tooltip_text(Some(
                    "Leave blank for the whole PDF or enter up to eight ranges in page order.",
                ));
                entry.add_css_class("page-range");
                controls.append(&label);
                controls.append(&entry);
                body.append(&controls);
                pages = Some(entry);
            }
        }
        let row = gtk::Box::new(H, 10);
        let note = if matches!(file.payload, Payload::Recover(_)) {
            ui::label(file.delivery(), "minor")
        } else if file.stale {
            ui::label("File changed or missing. Sending is paused.", "error")
        } else if web {
            ui::label(
                "Send uploads this entire file to ChatGPT. The local folder path stays on this device.",
                "minor",
            )
        } else if edit_pages.is_some() && matches!(original.payload, Payload::Extracted(..)) {
            ui::label(
                "Your current text stays attached until you review and accept the new selection.",
                "minor",
            )
        } else if candidate.is_some()
            && matches!(&file.payload,Payload::Extracted(_,pages) if pages.selection().is_some())
        {
            ui::label(
                "Adds this excerpt, filename and selected page numbers to your draft.",
                "minor",
            )
        } else if candidate.is_some() && extracted {
            ui::label(
                "Adds this text and filename to the draft. Images and layout are omitted.",
                "minor",
            )
        } else {
            ui::label(file.delivery(), "minor")
        };
        note.set_wrap(true);
        note.add_css_class("catalog-note");
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        note.set_hexpand(true);
        row.append(&note);
        let weak = Rc::downgrade(self);
        let revert = (!file.stale && extracted && candidate.is_none()).then(|| file.path_only());
        let label = if recovery.is_some() {
            "Attach file"
        } else if revert.is_some() {
            "Path only"
        } else if extracted {
            "Use text"
        } else {
            "Use update"
        };
        let extractable =
            !web && matches!(file.payload, Payload::Local) && document::supported(&original.path);
        if let Some(next) = candidate.or(revert) {
            let apply = gtk::Button::new();
            let style = if matches!(next.payload, Payload::Local) && extracted {
                Style::Key
            } else {
                Style::Primary
            };
            press::key(&apply, &ui::label(label, "action"), style);
            let next = RefCell::new(Some(next));
            apply.connect_clicked(move |b| {
                let Some(d) = weak
                    .upgrade()
                    .filter(|d| d.enabled.get() && d.epoch.get() == owner && b.is_mapped())
                else {
                    return;
                };
                let Some(next) = next.take() else { return };
                let result = replace(&mut d.files.borrow_mut(), i, next);
                if let Err(e) = result {
                    b.set_sensitive(false);
                    note.add_css_class("error");
                    note.set_text(e);
                } else {
                    d.render();
                }
            });
            row.append(&apply);
        } else if original.stale || extractable {
            let reload = gtk::Button::new();
            let version = if original.stale {
                None
            } else {
                original.version.clone()
            };
            let label = if recovery.is_some() {
                "Check file"
            } else if version.is_some() {
                "Extract text"
            } else {
                "Reload"
            };
            press::key(&reload, &ui::label(label, "action"), Style::Key);
            let path = PathBuf::from(&original.path);
            let window = win.downgrade();
            if let Some(entry) = &pages {
                let button = reload.downgrade();
                entry.connect_activate(move |_| {
                    if let Some(button) = button
                        .upgrade()
                        .filter(|b| b.is_sensitive() && b.is_mapped())
                    {
                        button.emit_clicked();
                    }
                });
                reload
                    .bind_property("sensitive", entry, "sensitive")
                    .sync_create()
                    .build();
            }
            reload.connect_clicked(move |b| {
                let pages = match pages
                    .as_ref()
                    .map(|e| document::Pages::parse(&e.text()))
                    .transpose()
                {
                    Ok(selection) => selection.unwrap_or_default(),
                    Err(error) => {
                        note.add_css_class("error");
                        note.set_text(error);
                        return;
                    }
                };
                b.set_sensitive(false);
                let version = version.clone();
                let recovery = recovery.clone();
                if version.is_some() {
                    note.remove_css_class("error");
                    note.set_text("Extracting text locally…");
                }
                let (path, weak, window, button, note) = (
                    path.clone(),
                    weak.clone(),
                    window.clone(),
                    b.downgrade(),
                    note.clone(),
                );
                glib::MainContext::default().spawn_local(async move {
                    let result = gio::spawn_blocking(move || match (recovery, version) {
                        (Some((expected, kind)), _) => {
                            kind.check(&path, &expected).map_err(str::to_owned)
                        }
                        (_, Some(expected)) => File::extract(&path, expected, pages),
                        _ => File::reload(&path).map_err(|_| {
                            "Cannot reload this file. Remove it or choose it again.".to_string()
                        }),
                    })
                    .await;
                    let Some(b) = button.upgrade().filter(|b| b.is_mapped()) else {
                        return;
                    };
                    let Some(d) = weak
                        .upgrade()
                        .filter(|d| d.epoch.get() == owner && d.enabled.get())
                    else {
                        return;
                    };
                    let Some(w) = window.upgrade() else { return };
                    match result.unwrap_or_else(|_| Err("Cannot read this file.".into())) {
                        Ok(new) => d.sheet(&w, i, Some(new), None),
                        Err(error) => {
                            note.add_css_class("error");
                            note.set_text(&error);
                            b.set_sensitive(true);
                        }
                    }
                });
            });
            row.append(&reload);
        }
        body.append(&row);
        win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
        // Shrink the tall review sheet back to the page picker on Edit.
        if edit_pages.is_some() {
            win.set_default_size(win.width().max(540), 1);
        }
        close.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inspect-{}", glib::uuid_string_random()));
        fs::create_dir(&dir).unwrap();
        dir.join("sample")
    }

    fn extracted(from: &File, text: &str) -> File {
        let mut next = from.path_only();
        next.size = text.len() as u64;
        next.payload = Payload::Extracted(text.to_owned(), document::Pages::default());
        next
    }

    #[test]
    fn selected_pages_replace_the_previous_review_without_sending_the_path() {
        let path = fixture().with_extension("pdf");
        fs::write(&path, "%PDF-1.6").unwrap();
        let mut files = vec![File::load(path.clone()).unwrap()];
        let full = extracted(&files[0], "old excerpt");
        replace(&mut files, 0, full).unwrap();
        let mut selected = files[0].path_only();
        let body = "Wrocław\n\nMonth 4";
        selected.size = body.len() as u64;
        selected.payload =
            Payload::Extracted(body.into(), document::Pages::parse("2-3, 5").unwrap());
        replace(&mut files, 0, selected).unwrap();
        let mut input = vec![json!({"type":"text","text":"Read","text_elements":[]})];
        files[0].add(&mut input);
        let prompt = input[0]["text"].as_str().unwrap();
        let raw = prompt
            .strip_prefix("Read")
            .unwrap()
            .strip_prefix(START)
            .unwrap()
            .strip_suffix(END)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(raw).unwrap(),
            json!({"name":"sample.pdf","text":body,"pages":"2-3, 5"})
        );
        assert_eq!(
            history(&Value::Array(input)),
            ("Read".into(), vec!["TEXT  sample.pdf · pp. 2-3, 5".into()])
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn document_text_requires_a_current_source_and_fits_the_draft() {
        let path = fixture().with_extension("pdf");
        fs::write(&path, "%PDF-1.6").unwrap();
        let mut files = vec![
            File::load(path.clone()).unwrap(),
            File::load(path.clone()).unwrap(),
        ];
        let review = "Łódź\n</codex-file>\n";
        files[1].size = MAX_TOTAL - review.len() as u64 + 1;
        let proposed = extracted(&files[0], review);
        assert!(replace(&mut files, 0, proposed).is_err());
        assert_eq!(files[0].kind(), "PATH");
        files[1].size -= 1;
        let proposed = extracted(&files[0], review);
        replace(&mut files, 0, proposed).unwrap();
        let mut input = vec![json!({"type":"text","text":"Compare","text_elements":[]})];
        files[0].add(&mut input);
        let prompt = input[0]["text"].as_str().unwrap();
        assert!(!prompt.contains(&files[0].path));
        let raw = prompt
            .strip_prefix("Compare")
            .unwrap()
            .strip_prefix(START)
            .unwrap()
            .strip_suffix(END)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(raw).unwrap(),
            json!({"name":"sample.pdf","text":review})
        );
        assert_eq!(
            history(&Value::Array(input)),
            ("Compare".into(), vec!["TEXT  sample.pdf".into()])
        );
        let sources = DocumentSources(vec![(
            files[0].path.clone(),
            files[0].version.clone().unwrap(),
        )]);
        assert!(sources.current());
        let revert = files[0].path_only();
        replace(&mut files, 0, revert).unwrap();
        assert_eq!(files[0].size, 0);
        let proposed = extracted(&files[0], review);
        fs::write(&path, "edited").unwrap();
        assert!(!sources.current());
        assert!(replace(&mut files, 0, proposed).is_err());
        let updated = File::load(path.clone()).unwrap();
        files[0].stale = true;
        assert!(replace(&mut files, 0, extracted(&updated, review)).is_err());
        replace(&mut files, 0, updated).unwrap();
        assert_eq!(files[0].kind(), "PATH");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn updated_path_is_staged_and_revalidated_before_becoming_text() {
        let path = fixture();
        fs::write(&path, b"\0binary").unwrap();
        let mut files = vec![File::load(path.clone()).unwrap()];
        fs::write(&path, "first edit").unwrap();
        files[0].stale = !files[0].current();
        let candidate = File::reload(&path).unwrap();
        fs::write(&path, "second edit").unwrap();
        assert!(replace(&mut files, 0, candidate).is_err());
        assert_eq!(files[0].kind(), "PATH");
        assert!(files[0].stale);
        replace(&mut files, 0, File::reload(&path).unwrap()).unwrap();
        assert!(matches!(&files[0].payload, Payload::Text(s) if s=="second edit"));
        assert!(!files[0].stale);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn updated_file_must_still_fit_the_whole_draft() {
        let path = fixture();
        fs::write(&path, "one").unwrap();
        let mut files = vec![
            File::load(path.clone()).unwrap(),
            File::load(path.clone()).unwrap(),
        ];
        files[0].stale = true;
        files[1].size = MAX_TOTAL - 3;
        fs::write(&path, "more").unwrap();
        assert!(replace(&mut files, 0, File::reload(&path).unwrap()).is_err());
        assert!(files[0].stale);
        files[1].size -= 1;
        replace(&mut files, 0, File::reload(&path).unwrap()).unwrap();
        assert_eq!(files[0].size, 4);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn replacing_an_image_with_a_symlink_prevents_preview_and_update() {
        let path = fixture();
        let bytes = b"\x89PNG\r\n\x1a\n";
        fs::write(&path, bytes).unwrap();
        let image = File::load(path.clone()).unwrap();
        let version = image.version.as_ref().unwrap();
        assert_eq!(read_bytes(&path, version).unwrap(), bytes);
        let target = path.with_extension("other");
        fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        assert!(read_bytes(&path, version).is_none());
        assert!(File::reload(&path).is_err());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
