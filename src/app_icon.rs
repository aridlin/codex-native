use gtk::{gdk, gdk_pixbuf::Pixbuf, gio, glib, prelude::*};
use std::{os::unix::fs::MetadataExt, path::Path};

const NAME: &str = "io.github.aridlin.CodexNative";
const SVG: &[u8] = include_bytes!("../art/codex-native.svg");
const V030_SHA256: &str = "820231c123869784414d5f777a889f63c481a6fc170fe137e858dc4d1a85c4ac";

// Binary-only updates leave the old launcher artwork behind. Change only the
// unmodified v0.3.0 file and let GIO reject edits made since the read.
fn upgrade_legacy(path: &Path) {
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.nlink() == 1 && m.len() == 507)
    {
        return;
    }
    let file = gio::File::for_path(path);
    let Ok((old, Some(etag))) = file.load_contents(gio::Cancellable::NONE) else {
        return;
    };
    if glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &old).as_deref()
        == Some(V030_SHA256)
    {
        let _ = file.replace_contents(
            SVG,
            Some(&etag),
            false,
            gio::FileCreateFlags::REPLACE_DESTINATION,
            gio::Cancellable::NONE,
        );
    }
}

fn embedded(window: &gtk::ApplicationWindow) {
    let Some(surface) = window.surface().and_downcast::<gdk::Toplevel>() else {
        return;
    };
    // Render each size from the vector so a small panel gets a sharp mark.
    let bytes = glib::Bytes::from_static(SVG);
    let icons: Vec<_> = [16, 24, 32, 48, 64, 128]
        .into_iter()
        .filter_map(|size| {
            let stream = gio::MemoryInputStream::from_bytes(&bytes);
            let image =
                Pixbuf::from_stream_at_scale(&stream, size, size, true, gio::Cancellable::NONE)
                    .ok()?;
            Some(gdk::Texture::for_pixbuf(&image))
        })
        .collect();
    if !icons.is_empty() {
        surface.set_icon_list(&icons);
    }
}

pub fn mount(window: &gtk::ApplicationWindow) {
    let installed = super::updates::installed();
    if installed {
        let path = glib::user_data_dir()
            .join("icons/hicolor/scalable/apps")
            .join(format!("{NAME}.svg"));
        upgrade_legacy(&path);
    }
    gtk::Window::set_default_icon_name(NAME);
    window.set_icon_name(Some(NAME));

    // A real installation can supply a user-selected theme override. A
    // portable copy also needs its own pixels without installing any files.
    if installed && gtk::IconTheme::for_display(&WidgetExt::display(window)).has_icon(NAME) {
        return;
    }
    window.connect_realize(embedded);
    if window.is_realized() {
        embedded(window);
    }
}
