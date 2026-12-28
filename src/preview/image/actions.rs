//! Clipboard gets image pixels, Save As gets the unmodified original. Retain
//! the already checked descriptor so no path is reinterpreted at save time.
use super::super::{H, Pane, action, click, icon, pdf::Version};
use super::region::Region;
use gtk::{cairo, gdk, gio, glib, prelude::*};
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{FileExt as _, OpenOptionsExt},
    path::Path,
    rc::Rc,
    sync::Arc,
};

const CHANGED: &str = "Image changed. Reopen it before saving.";

#[derive(Clone)]
enum Source {
    Embedded(Arc<[u8]>),
    Local(Arc<File>, Version),
}

#[derive(Clone)]
pub(in crate::preview) struct Original {
    source: Source,
    format: &'static str,
}

impl Original {
    pub(in crate::preview) fn embedded(bytes: Arc<[u8]>) -> Result<Self, String> {
        let format = super::image_format(&bytes).ok_or("Unsupported image format.")?;
        Ok(Self {
            source: Source::Embedded(bytes),
            format,
        })
    }

    pub(in crate::preview) fn local(
        file: File,
        version: Version,
        format: &'static str,
    ) -> Result<Self, String> {
        Self::length(&file, version)?;
        Ok(Self {
            source: Source::Local(Arc::new(file), version),
            format,
        })
    }

    fn length(file: &File, version: Version) -> Result<usize, String> {
        let meta = file.metadata().map_err(|_| CHANGED)?;
        if Version::from(&meta) != version || meta.len() > (128 * super::super::MB) as u64 {
            return Err(CHANGED.into());
        }
        Ok(meta.len() as usize)
    }

    fn name(&self, label: &str) -> String {
        let path = Path::new(label);
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or_default();
        let valid = ext.eq_ignore_ascii_case(self.format)
            || (self.format == "jpeg" && ext.eq_ignore_ascii_case("jpg"));
        if valid
            && !label.starts_with('.')
            && label.len() <= 240
            && label
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
        {
            return label.into();
        }
        format!("image.{}", self.format)
    }

    fn save_new(&self, dest: &Path) -> Result<(), String> {
        let mut contents;
        let bytes = match &self.source {
            Source::Embedded(bytes) => &bytes[..],
            Source::Local(file, version) => {
                // Check for edits both before and after the read. Don't create
                // any destination until the complete snapshot is available.
                contents = vec![0; Self::length(file, *version)?];
                file.read_exact_at(&mut contents, 0).map_err(|_| CHANGED)?;
                Self::length(file, *version)?;
                &contents[..]
            }
        };
        let mut out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dest)
            .map_err(|e| {
                if e.kind() == ErrorKind::AlreadyExists {
                    "Choose a new name. That file already exists.".to_string()
                } else {
                    e.to_string()
                }
            })?;
        out.write_all(bytes)
            .and_then(|_| out.flush())
            .map_err(|e| format!("Copy incomplete. {e}"))
    }
}

pub(in crate::preview) struct Actions {
    pub row: gtk::Box,
    pub copy: gtk::Button,
    pub save: gtk::Button,
    pub(in crate::preview) region: Region,
    pub(super) current: RefCell<Option<(Original, cairo::ImageSurface)>>,
}

impl Actions {
    pub fn new() -> Self {
        let row = gtk::Box::new(H, 4);
        let copy = icon("edit-copy-symbolic", "Copy image · Ctrl C");
        copy.update_property(&[gtk::accessible::Property::Label("Copy image")]);
        let save = action("SAVE AS");
        save.set_tooltip_text(Some("Save the original image as a new file · Ctrl S"));
        let region = Region::new();
        row.append(&region.button);
        row.append(&copy);
        row.append(&save);
        row.set_visible(false);
        Self {
            row,
            copy,
            save,
            region,
            current: RefCell::default(),
        }
    }

    pub fn clear(&self) {
        self.current.take();
        self.region.clear();
        self.copy.set_sensitive(true);
        self.row.set_visible(false);
    }

    pub fn show(&self, source: Original, surface: cairo::ImageSurface, original: (u32, u32)) {
        let (w, h) = (surface.width(), surface.height());
        let note = if (w as u32, h as u32) != original {
            format!(
                "Copy preview at {w} × {h} px · Ctrl C\nSave As keeps the original {} × {} px.",
                original.0, original.1
            )
        } else {
            format!("Copy image at {w} × {h} px · Ctrl C")
        };
        self.region.set_tip(
            format!("{note}\nFirst frame without preview rotation."),
            &self.copy,
        );
        self.current.replace(Some((source, surface)));
        self.row.set_visible(true);
    }
}

pub(in crate::preview) fn connect(s: &Pane) {
    let actions = &s.pdf.actions;
    actions.region.connect(s);
    click(s, &actions.copy, |s| {
        let current = s.pdf.actions.current.borrow();
        let Some((_, surface)) = current.as_ref() else {
            return;
        };
        #[cfg(target_endian = "little")]
        let format = gdk::MemoryFormat::B8g8r8a8Premultiplied;
        #[cfg(target_endian = "big")]
        let format = gdk::MemoryFormat::A8r8g8b8Premultiplied;
        let result = if s.pdf.actions.region.active() {
            s.pdf
                .actions
                .region
                .crop(surface, s.pdf.rotation.get())
                .and_then(|part| {
                    let (w, h) = (part.width(), part.height());
                    let pixels = glib::Bytes::from_owned(part.take_data().ok()?);
                    Some((w, h, pixels))
                })
        } else {
            let mut result = None;
            let _ = surface.with_data(|bytes| {
                result = Some((surface.width(), surface.height(), glib::Bytes::from(bytes)));
            });
            result
        };
        if let Some((w, h, pixels)) = result {
            let texture = gdk::MemoryTexture::new(w, h, format, &pixels, 4 * w as usize);
            s.root.clipboard().set_texture(&texture);
            s.status(&format!("Copied {w} × {h} px"));
        } else {
            s.status("Image unavailable.");
        }
    });
    click(s, &actions.save, |s| {
        let Some((source, _)) = s.pdf.actions.current.borrow().clone() else {
            return;
        };
        let Some(window) = s.window.upgrade() else {
            return;
        };
        if s.saving.replace(true) {
            return;
        }
        let epoch = s.epoch.get();
        let name = source.name(&s.name.text());
        let weak = Rc::downgrade(s);
        glib::MainContext::default().spawn_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title("Save original image as")
                .initial_name(name)
                .build();
            let result = dialog.save_future(Some(&window)).await;
            let Some(s) = weak.upgrade() else { return };
            if s.epoch.get() != epoch || !s.root.is_mapped() {
                s.saving.set(false);
                return;
            }
            let message = match result {
                Ok(target) => {
                    s.status("Saving original…");
                    let path = target.path();
                    match gio::spawn_blocking(move || {
                        source.save_new(&path.ok_or("Choose a local file.")?)
                    })
                    .await
                    {
                        Ok(Ok(())) => "Original saved".to_owned(),
                        Ok(Err(err)) => err,
                        Err(_) => "Could not save this image.".to_owned(),
                    }
                }
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled) =>
                {
                    s.saving.set(false);
                    return;
                }
                Err(e) => e.to_string(),
            };
            s.saving.set(false);
            if s.epoch.get() == epoch {
                s.status(&message);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn chooser_uses_safe_image_names_only() {
        let src = Original::embedded(Arc::from(&[255u8, 216, 255][..])).unwrap();
        assert_eq!(src.name("Sunrise photo.JPG"), "Sunrise photo.JPG");
        for bad in [
            "../other.jpg",
            ".hidden.jpg",
            "/tmp/file.jpg",
            "x.desktop",
            "x.png",
            "x\u{202e}.jpg",
            "",
        ] {
            assert_eq!(src.name(bad), "image.jpeg");
        }
    }

    #[test]
    fn save_preserves_exact_bytes_and_rejects_rewrites() {
        let root = std::env::temp_dir().join(format!(
            "preview-image-{}-{}",
            std::process::id(),
            glib::monotonic_time()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("source.gif");
        let dest = root.join("saved.gif");
        let bytes = b"GIF89atest second frame";
        let embedded = Original::embedded(Arc::from(bytes.as_slice())).unwrap();
        embedded.save_new(&path).unwrap();
        let file = File::open(&path).unwrap();
        let version = Version::from(&file.metadata().unwrap());
        let local = Original::local(file, version, "gif").unwrap();
        local.save_new(&dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), bytes);
        assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o077, 0);
        fs::write(&dest, b"existing").unwrap();
        assert!(embedded.save_new(&dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        fs::write(&path, b"changed").unwrap();
        let retry = root.join("retry");
        assert_eq!(local.save_new(&retry).unwrap_err(), CHANGED);
        assert!(!retry.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
