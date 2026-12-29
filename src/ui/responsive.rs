//! A resize can cross a breakpoint in one compositor event. The previous
//! header and pinned sidebar must not become the next window's minimum size.
use super::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct Adaptive {
        pub(super) column: glib::WeakRef<gtk::Box>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Adaptive {
        const NAME: &'static str = "CodexAdaptivePane";
        type Type = super::Adaptive;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for Adaptive {
        fn dispose(&self) {
            if let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }
    impl WidgetImpl for Adaptive {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }
        fn measure(&self, axis: gtk::Orientation, size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            if axis == H {
                let (min, nat, _, _) = child.measure(H, -1);
                let required = match self.column.upgrade() {
                    // Ignore only the space reserved for the collapsible drawer.
                    Some(main) => (min - main.margin_start()).max(0),
                    None => min.min(570),
                };
                (required, nat, -1, -1)
            } else {
                let width = if size < 0 {
                    -1
                } else {
                    size.max(child.measure(H, -1).0)
                };
                child.measure(V, width)
            }
        }
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                // Surface layout switches to the drawer and grouped actions.
                // Keep the outgoing row valid during that allocation too.
                child.allocate(width.max(child.measure(H, -1).0), height, baseline, None);
            }
        }
    }
}
glib::wrapper! {
    pub struct Adaptive(ObjectSubclass<imp::Adaptive>) @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
pub(super) fn pane(child: &impl IsA<gtk::Widget>) -> Adaptive {
    let pane: Adaptive = glib::Object::new();
    child.set_parent(&pane);
    pane
}

pub(super) fn column(child: &gtk::Box, main: &gtk::Box) -> Adaptive {
    let pane = pane(child);
    pane.imp().column.set(Some(main));
    pane
}

pub(super) fn files(
    header: &gtk::Box,
    buttons: [&gtk::Button; 3],
    tx: &Sender,
) -> impl Fn(i32) + Clone + use<> {
    let wide = gtk::Box::new(H, 10);
    header.append(&wide);
    let menu = gtk::MenuButton::new();
    menu.add_css_class("file-tools");
    menu.set_tooltip_text(Some("Canvas, file previews and chat files"));
    menu.set_child(Some(&crate::icons::icon("workspace-tree")));
    menu.set_always_show_arrow(true);
    menu.set_visible(false);
    header.append(&menu);
    let popup = gtk::Popover::new();
    let list = gtk::Box::new(V, 5);
    list.add_css_class("compact-fields");
    list.append(&label("FILES   /   CANVAS", "section"));
    let entries = [
        ("document-new-symbolic", "Open Canvas", "Ctrl Shift C"),
        ("document-open-symbolic", "Preview a file", "Ctrl P"),
        ("workspace-tree", "Browse folder", "Ctrl Shift E"),
    ];
    let entry = |icon: &str, title: &str, shortcut: &str| {
        let item = gtk::Button::new();
        let row = gtk::Box::new(H, 9);
        row.set_margin_start(10);
        row.set_margin_end(15);
        row.append(&crate::icons::icon(icon));
        let caption = label(title, "");
        caption.set_hexpand(true);
        row.append(&caption);
        row.append(&label(shortcut, "minor"));
        press::key(&item, &row, Style::Key);
        list.append(&item);
        let pop = popup.downgrade();
        item.connect_clicked(move |_| {
            if let Some(pop) = pop.upgrade() {
                pop.popdown();
            }
        });
        item
    };
    for (source, (icon, title, shortcut)) in buttons.into_iter().zip(entries) {
        wide.append(source);
        let item = entry(icon, title, shortcut);
        for property in ["visible", "sensitive"] {
            source
                .bind_property(property, &item, property)
                .sync_create()
                .build();
        }
        let button = source.downgrade();
        item.connect_clicked(move |_| {
            if let Some(button) = button.upgrade() {
                button.emit_clicked();
            }
        });
    }
    on(
        &entry(
            "mail-attachment-symbolic",
            "Files from messages",
            "Ctrl Shift J",
        ),
        tx,
        || Event::ChatFiles,
    );
    popup.set_child(Some(&list));
    menu.set_popover(Some(&popup));
    let wide = wide.downgrade();
    let menu = menu.downgrade();
    move |width| {
        if let (Some(wide), Some(menu)) = (wide.upgrade(), menu.upgrade()) {
            let narrow = width < 820;
            if !narrow && menu.is_visible() {
                menu.popdown();
            }
            wide.set_visible(!narrow);
            wide.set_spacing(if width < 980 { 4 } else { 10 });
            menu.set_visible(narrow);
        }
    }
}
