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
    if old.path != next.path || !old.stale || !next.current() {
        return Err("File changed again. Close and inspect the attachment again.");
    }
    if files.iter().map(|f| f.size).sum::<u64>() - old.size + next.size > MAX_TOTAL {
        return Err("This update would exceed the 40 MiB attachment limit.");
    }
    files[i] = next;
    Ok(())
}

fn read_image(path: &Path, expected: &Version) -> Option<Vec<u8>> {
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
                    read_image(&path, &version)?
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
        if self.version.is_some() || self.size > 0 {
            let bytes = self.version.as_ref().map_or(self.size, |v| v.2);
            let size = glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS);
            line.append(&ui::label(&size, "minor"));
        }
        body.append(&line);
        if !self.path.is_empty() {
            let path = ui::short(&self.path);
            path.add_css_class("minor");
            path.set_selectable(true);
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            path.set_tooltip_text(Some(&self.path));
            body.append(&path);
        }
        match &self.payload {
            Payload::Text(text) if !text.is_empty() => {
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
                    .min_content_height(162)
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
            Payload::Local => "Sends only the path. Reading the file requires local access.",
            Payload::Image => "Sends the selected image from disk.",
            Payload::Paste(_) => "Sends this clipboard image as a PNG.",
            Payload::App => "Mentions this connected app.",
            Payload::Skill => "Requests this installed skill.",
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
        self.sheet(&win, i, None);
        win.present();
    }

    fn sheet(self: &Rc<Self>, win: &gtk::Window, i: usize, candidate: Option<File>) {
        let files = self.files.borrow();
        let Some(file) = candidate.as_ref().or_else(|| files.get(i)) else {
            return;
        };
        let body = gtk::Box::new(V, 9);
        body.add_css_class("file-inspect");
        let head = gtk::Box::new(H, 8);
        let title = if candidate.is_some() {
            "REVIEW UPDATE"
        } else {
            "ATTACHMENT"
        };
        let title = ui::label(&format!("{title}   /   {}", file.kind()), "section");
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
        let row = gtk::Box::new(H, 10);
        let note = if file.stale {
            ui::label("File changed or missing. Sending is paused.", "error")
        } else {
            ui::label(file.delivery(), "minor")
        };
        note.set_wrap(true);
        note.add_css_class("catalog-note");
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        note.set_hexpand(true);
        row.append(&note);
        let owner = self.epoch.get();
        let weak = Rc::downgrade(self);
        if let Some(next) = candidate {
            let apply = gtk::Button::new();
            press::key(&apply, &ui::label("Use update", "action"), Style::Primary);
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
        } else if file.stale {
            let reload = gtk::Button::new();
            press::key(&reload, &ui::label("Reload", "action"), Style::Key);
            let path = PathBuf::from(&file.path);
            let window = win.downgrade();
            reload.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (path, weak, window, button, note) = (
                    path.clone(),
                    weak.clone(),
                    window.clone(),
                    b.downgrade(),
                    note.clone(),
                );
                glib::MainContext::default().spawn_local(async move {
                    let result = gio::spawn_blocking(move || File::reload(&path)).await;
                    let Some(b) = button.upgrade().filter(|b| b.is_mapped()) else {
                        return;
                    };
                    let Some(d) = weak.upgrade().filter(|d| d.epoch.get() == owner) else {
                        return;
                    };
                    if let Ok(Ok(new)) = result
                        && let Some(w) = window.upgrade()
                    {
                        d.sheet(&w, i, Some(new));
                    } else {
                        note.set_text("Cannot reload this file. Remove it or choose it again.");
                        b.set_sensitive(true);
                    }
                });
            });
            row.append(&reload);
        }
        body.append(&row);
        win.set_child(Some(&press::plate(&body, &body, Style::Paper)));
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
        assert_eq!(read_image(&path, version).unwrap(), bytes);
        let target = path.with_extension("other");
        fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        assert!(read_image(&path, version).is_none());
        assert!(File::reload(&path).is_err());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
