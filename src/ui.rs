use crate::press::{self, Style, plate};
use crate::{Event, Sender, chat::Input, emit};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{cell::Cell, path::PathBuf, rc::Rc};

mod draft;
mod responsive;

type Layout = Rc<dyn Fn(i32, i32)>;

// A DropDown can keep its own popup open after its parent changes. Dismiss
// it before moving the fields so it cannot consume the next settings click.
fn close_field_popups(widget: &gtk::Widget) {
    if let Some(popup) = widget.downcast_ref::<gtk::Popover>() {
        if popup.get_visible() {
            popup.popdown();
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        close_field_popups(&current);
    }
}

pub struct Ui {
    pub connection: crate::connection::Banner,
    pub notices: gtk::Box,
    pub window: gtk::ApplicationWindow,
    pub switcher: crate::task_menu::Switcher,
    pub tabs: crate::tabs::Bar,
    pub travel: gtk::Box,
    pub back: gtk::Button,
    pub forward: gtk::Button,
    pub list: gtk::ListBox,
    pub archive: gtk::ToggleButton,
    pub recent_filter: crate::library::RecentFilter,
    pub section_bar: gtk::Box,
    pub section_label: gtk::Label,
    pub search: gtk::SearchEntry,
    pub usage: crate::usage::Usage,
    pub preview: crate::preview::Preview,
    pub explore: gtk::Button,
    pub goal: gtk::Button,
    pub goal_label: gtk::Label,
    pub history_search: crate::history_search::Search,
    pub forget: gtk::Button,
    pub import: gtk::Button,
    pub source_info: gtk::Label,
    pub remote: crate::remote::Remote,
    pub sign_in: crate::sign_in::SignIn,
    pub workspaces: crate::workspaces::Workspaces,
    sidebar: gtk::Box,
    pub account: gtk::Label,
    pub new: gtk::Button,
    pub more: gtk::Button,

    main: gtk::Box,
    head: gtk::Box,
    foot: gtk::Box,
    layout: Rc<std::cell::RefCell<Layout>>,
    pub page: Page,
}

// Separate the live conversation widgets from window-wide services. Hidden
// work has its own transcript, composer, question form and review controls.
pub struct Page {
    pub flow: crate::flow::Controls,
    pub hero: gtk::Overlay,
    pub last_chat: gtk::Button,
    pub panel: gtk::Overlay,
    pub col: gtk::Box,
    pub action: gtk::Label,
    pub title: gtk::Label,
    pub goal_summary: crate::goal::Summary,
    pub transcript: gtk::Box,
    pub review: gtk::DropDown,
    pub switch: gtk::ToggleButton,
    code_choice: gtk::ToggleButton,
    pub chat_notice: gtk::Label,
    pub plan_connect: gtk::Button,
    pub plan_model: gtk::Button,
    pub profile: gtk::Button,
    pub profile_caption: gtk::Label,
    pub plan_caption: gtk::Label,
    pub plan_usage: gtk::LinkButton,
    pub plan_delete: gtk::Button,
    pub web_external: gtk::Button,
    pub chat_tip: gtk::Label,
    pub partial: gtk::Button,
    pub connect: gtk::Button,
    pub web_window: gtk::Button,
    pub web_offline: gtk::Button,
    pub web_refresh: gtk::Button,
    pub disconnect: gtk::Button,
    hero_name: gtk::Stack,
    placeholder: gtk::Label,
    meta: gtk::Box,
    web_bar: gtk::Box,
    codex_tools: gtk::Box,
    pub approvals: gtk::Box,
    pub questions: crate::questions::Questions,
    pub plan: gtk::ToggleButton,
    pub proposal: crate::plans::Attachment,
    pub attachments: crate::attachments::Attachments,
    pub browser: gtk::ToggleButton,
    pub unpin: gtk::Button,
    pub follow: crate::scroll::Follow,
    pub find: Rc<crate::find::Find>,
    hints: gtk::Label,
    pub history: gtk::ScrolledWindow,
    pub older: gtk::Button,
    pub prompt: gtk::TextView,
    editor: draft::Editor,
    pub recall: crate::recall::Recall,
    pub picker: crate::palette::Picker,
    pub suggestions: crate::suggestions::Suggestions,
    pub send: gtk::Button,
    setting_choice: Rc<Cell<bool>>,
    pub model: gtk::DropDown,
    pub live_model: gtk::Button,
    pub live_model_caption: gtk::Label,
    pub settings_hint: gtk::Label,
    pub effort: gtk::DropDown,
    pub mode: gtk::DropDown,
    pub folder: gtk::Button,
    pub status: gtk::Label,
    pub spinner: gtk::DrawingArea,
    pub progress: crate::progress::Progress,

    pub header: gtk::Box,
    pub footer: gtk::Box,
    pub layout: Layout,
}
impl std::ops::Deref for Ui {
    type Target = Page;
    fn deref(&self) -> &Page {
        &self.page
    }
}
impl std::ops::DerefMut for Ui {
    fn deref_mut(&mut self) -> &mut Page {
        &mut self.page
    }
}

pub fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}
fn icon(name: &str, tip: &str) -> gtk::Button {
    let b = crate::icons::button(name);
    b.set_tooltip_text(Some(tip));
    b
}
pub fn short(text: &str) -> gtk::Label {
    let l = label(text, "");
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_hexpand(true);
    l.set_width_chars(1);
    l
}
pub fn searchable_menu(names: &[&str], accessible_name: &str) -> gtk::DropDown {
    let menu = gtk::DropDown::from_strings(names);
    menu.set_expression(Some(gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<gtk::Expression>,
        "string",
    )));
    menu.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    menu.set_enable_search(names.len() > 6);
    menu.update_property(&[gtk::accessible::Property::Label(accessible_name)]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let Some(row) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let name = short("");
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(38);
        row.set_child(Some(&name));
    });
    factory.connect_bind(|_, object| {
        let Some(row) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(name) = row.item().and_downcast::<gtk::StringObject>()
            && let Some(label) = row.child().and_downcast::<gtk::Label>()
        {
            label.set_text(&name.string());
            label.set_tooltip_text(Some(&name.string()));
        }
    });
    menu.set_factory(Some(&factory));
    menu
}
pub fn content(view: &gtk::TextView) -> String {
    let b = view.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).into()
}
fn on(b: &gtk::Button, tx: &Sender, action: fn() -> Event) {
    let tx = tx.clone();
    b.connect_clicked(move |_| emit(&tx, action()));
}

pub fn product_icon(chat: bool) -> gtk::DrawingArea {
    crate::icons::icon(if chat {
        "product-chat"
    } else {
        "product-codex"
    })
}
mod lever;
fn menu_action(
    menu: &gtk::Popover,
    title: &str,
    tx: &Sender,
    action: fn() -> Input,
) -> gtk::Button {
    let b = gtk::Button::with_label(title);
    let weak = menu.downgrade();
    let tx = tx.clone();
    b.connect_clicked(move |_| {
        if let Some(menu) = weak.upgrade() {
            menu.popdown();
        }
        emit(&tx, Event::Chat(action()));
    });
    b
}
impl Ui {
    pub fn new(app: &gtk::Application, tx: &Sender) -> Self {
        let css = gtk::CssProvider::new();
        css.load_from_string(concat!(
            include_str!("style.css"),
            "\n",
            include_str!("tabs/strip.css")
        ));
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().unwrap(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        if let Some(settings) = gtk::Settings::default() {
            // Silence GTK's invalid-edit bell locally, including empty search and IME edits.
            settings.set_gtk_error_bell(false);
            if let Some(spec) = settings.find_property("gtk-interface-color-scheme") {
                if let Some(value) = glib::EnumClass::with_type(spec.value_type())
                    .and_then(|c| c.value_by_nick("dark").map(|v| v.to_value(&c)))
                {
                    settings.set_property_from_value("gtk-interface-color-scheme", &value);
                }
            } else {
                settings.set_gtk_application_prefer_dark_theme(true);
            }
        }
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Codex Native")
            .default_width(1120)
            .default_height(700)
            .build();
        let header = gtk::Box::new(H, 10);
        header.add_css_class("masthead");
        let brand = label("ARIDLIN", "brand");
        brand.set_ellipsize(gtk::pango::EllipsizeMode::End);
        header.append(&brand);
        let toggle = icon("sidebar-show-symbolic", "Toggle sidebar  ·  Ctrl+B");
        header.append(&toggle);
        let travel = gtk::Box::new(H, 0);
        travel.add_css_class("visits");
        travel.set_visible(false);
        let back = icon("go-previous-symbolic", "Previous chat  ·  Alt ←");
        let forward = icon("go-next-symbolic", "Next chat  ·  Alt →");
        for (button, previous) in [(&back, true), (&forward, false)] {
            travel.append(button);
            let send = tx.clone();
            button.connect_clicked(move |_| emit(&send, Event::Travel(previous)));
        }
        header.append(&travel);
        let switcher = crate::task_menu::Switcher::new(tx);
        header.append(&switcher.button);
        let head = gtk::Box::new(H, 0);
        head.set_hexpand(true);
        header.append(&head);
        let goal = gtk::Button::new();
        goal.add_css_class("goal-switch");
        let flag = gtk::Box::new(H, 5);
        flag.append(&crate::icons::icon("goal"));
        let goal_label = label("", "goal-status");
        goal_label.set_visible(false);
        flag.append(&goal_label);
        goal.set_child(Some(&flag));
        on(&goal, tx, || Event::Goal(crate::goal::Action::Open));
        header.append(&goal);
        let remote = crate::remote::Remote::new(&window, tx);
        let sign_in = crate::sign_in::SignIn::new(&window, tx);
        let workspaces = crate::workspaces::Workspaces::new(&window, tx);
        let preview = crate::preview::Preview::new(&window);
        let blank = icon("document-new-symbolic", "Open Canvas  ·  Ctrl+Shift+C");
        let p = preview.clone();
        blank.connect_clicked(move |_| p.reopen());
        let open = icon("document-open-symbolic", "Preview a file  ·  Ctrl+P");
        on(&open, tx, || Event::ChoosePreview);
        let explore = icon("workspace-tree", "Browse chat files  ·  Ctrl+Shift+E");
        on(&explore, tx, || Event::Explore);
        explore.set_visible(false);
        let file_tools = responsive::files(&header, [&blank, &open, &explore], tx);
        header.append(&workspaces.button);
        header.append(&sign_in.button);
        header.append(&remote.button);
        let controls = gtk::WindowControls::new(gtk::PackType::End);
        header.append(&controls);
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&responsive::pane(&plate(
            &header,
            &header,
            Style::Header,
        ))));
        window.set_titlebar(Some(&handle));
        let body = gtk::Box::new(V, 0);
        let tabs = crate::tabs::Bar::new(tx);
        body.append(tabs.widget());
        let connection = crate::connection::Banner::new(tx);
        body.append(&connection.row);
        let root = gtk::Overlay::new();
        root.set_vexpand(true);
        root.add_css_class("workspace");
        let split = gtk::Paned::new(H);
        split.set_start_child(Some(&root));
        split.set_end_child(Some(preview.widget()));
        split.set_resize_start_child(true);
        split.set_resize_end_child(false);
        split.set_shrink_start_child(false);
        split.set_shrink_end_child(false);
        split.set_vexpand(true);
        body.append(&split);
        let foot = gtk::Box::new(V, 0);
        body.append(&foot);
        let account = label("Connecting…", "account");
        let usage = crate::usage::Usage::new(tx);
        let paper = plate(&body, &body, Style::Paper);
        usage.mount(&paper);
        window.set_child(Some(&paper));
        let sidebar = gtk::Box::new(V, 8);
        sidebar.add_css_class("sidebar");
        sidebar.set_width_request(220);
        sidebar.set_halign(gtk::Align::Start);
        sidebar.set_hexpand(false);
        root.add_overlay(&sidebar);
        let new = gtk::Button::new();
        new.add_css_class("new");
        let row = gtk::Box::new(H, 10);
        row.append(&crate::icons::icon("document-edit-symbolic"));
        row.add_css_class("key-inner");
        row.append(&short("NEW CHAT"));
        row.append(&label("＋", ""));
        press::key(&new, &row, Style::Key);
        sidebar.append(&new);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search titles"));
        sidebar.append(&plate(&search, &search, Style::Field));
        let recent = gtk::Box::new(H, 4);
        let caption = label("RECENT", "section");
        caption.set_hexpand(true);
        let recent_filter = crate::library::RecentFilter::new(&caption, tx);
        recent.append(&recent_filter.button);
        let refresh = icon("view-refresh-symbolic", "Refresh chats");
        refresh.add_css_class("minor");
        let dots = gtk::MenuButton::new();
        dots.set_label("•••");
        dots.add_css_class("dots");
        dots.set_tooltip_text(Some("Chat actions and ChatGPT history"));
        let menu = gtk::Popover::new();
        let options = gtk::Box::new(V, 4);
        options.add_css_class("sources");
        options.append(&label("CHAT ACTIONS", "section"));
        for (text, event) in [
            (
                "Drafts  ·  Ctrl Shift D",
                (|| Event::Drafts) as fn() -> Event,
            ),
            ("Tasks  ·  Ctrl Shift K", || {
                Event::Board(crate::board::Action::Open)
            }),
            ("Activity  ·  Ctrl Shift X", || Event::Activity),
            ("All actions  ·  F1", || Event::Actions),
            ("Sections  ·  Ctrl Shift O", || {
                Event::Sections(crate::sections::Action::Open)
            }),
            ("Export chat to Markdown or PDF…", || Event::ShowExport),
            ("Chat files  ·  Ctrl Shift J", || Event::ChatFiles),
            ("Select chats…  ·  F8", crate::management::batch::open),
            ("Bookmarks  ·  F9", || Event::Bookmarks(None)),
        ] {
            let b = gtk::Button::with_label(text);
            let pop = menu.downgrade();
            let t = tx.clone();
            b.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown()
                }
                emit(&t, event());
            });
            options.append(&b);
        }
        options.append(&label("CHATGPT HISTORY", "section"));
        let source_info = label("Waiting for desktop history…", "minor");
        source_info.set_wrap(true);
        source_info.set_max_width_chars(32);
        options.append(&source_info);
        let import = menu_action(&menu, "Import export · ZIP or JSON", tx, || Input::Choose);
        let forget = menu_action(&menu, "Clear imported history", tx, || Input::Forget);
        forget.set_visible(false);
        options.append(&import);
        options.append(&forget);
        let actions_scroll = gtk::ScrolledWindow::builder()
            .child(&options)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(334)
            .build();
        menu.set_child(Some(&actions_scroll));
        dots.set_popover(Some(&menu));
        recent.append(&dots);
        let archive = crate::management::toggle(tx);
        let section = caption.clone();
        archive.connect_toggled(move |b| {
            section.set_text(if b.is_active() { "ARCHIVE" } else { "RECENT" })
        });
        recent.append(&archive);
        recent.append(&refresh);
        let history_search = crate::history_search::Search::new(&window, tx);
        recent.append(&history_search.button);
        sidebar.append(&recent);
        let section_bar = gtk::Box::new(H, 2);
        section_bar.add_css_class("section-bar");
        let section_button = gtk::Button::new();
        let content = gtk::Box::new(H, 6);
        content.append(&crate::icons::icon("folder-symbolic"));
        let section_label = short("");
        content.append(&section_label);
        section_button.set_child(Some(&content));
        section_button.set_tooltip_text(Some("Change section  ·  Ctrl Shift O"));
        on(&section_button, tx, || {
            Event::Sections(crate::sections::Action::Open)
        });
        section_bar.append(&section_button);
        let clear = icon("window-close-symbolic", "Show all chats");
        on(&clear, tx, || {
            Event::Sections(crate::sections::Action::Clear)
        });
        section_bar.append(&clear);
        section_bar.set_visible(false);
        sidebar.append(&section_bar);
        sidebar.append(&recent_filter.bar);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        let side_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        side_scroll.set_margin_top(5);
        side_scroll.set_margin_bottom(6);
        side_scroll.set_margin_start(5);
        side_scroll.set_margin_end(6);
        let pane = plate(&side_scroll, &list, Style::Panel);
        pane.set_vexpand(true);
        sidebar.append(&pane);
        let more = gtk::Button::with_label("Show more");
        more.add_css_class("minor");
        more.set_visible(false);
        sidebar.append(&more);
        let main = gtk::Box::new(V, 0);
        main.add_css_class("main");
        main.set_hexpand(true);
        // Keep history and preview controls still when an alert arrives.
        // Only a full-width preview needs its banner outside the chat pane.
        let notices = gtk::Box::new(V, 0);
        let column = gtk::Box::new(V, 0);
        column.append(&notices);
        column.append(&main);
        root.set_child(Some(&responsive::column(&column, &main)));
        main.bind_property("margin-start", &notices, "margin-start")
            .sync_create()
            .build();
        let outer = body.downgrade();
        let mount = connection.row.downgrade();
        let inner = column.downgrade();
        let slot = notices.downgrade();
        root.connect_visible_notify(move |pane| {
            if let (Some(outer), Some(mount), Some(inner), Some(slot)) = (
                outer.upgrade(),
                mount.upgrade(),
                inner.upgrade(),
                slot.upgrade(),
            ) {
                if pane.is_visible() && slot.parent().as_ref() == Some(outer.upcast_ref()) {
                    outer.remove(&slot);
                    inner.prepend(&slot);
                } else if !pane.is_visible() && slot.parent().as_ref() == Some(inner.upcast_ref()) {
                    inner.remove(&slot);
                    outer.insert_child_after(&slot, Some(&mount));
                }
            }
        });
        crate::text_size::mount(&root, &main);
        // A drawer on narrow windows avoids a sidebar-sized minimum width.
        let small = Rc::new(Cell::new(false));
        let compact = small.clone();
        let pane = main.downgrade();
        sidebar.connect_visible_notify(move |bar| {
            if let Some(main) = pane.upgrade() {
                main.set_margin_start(if !compact.get() && bar.is_visible() {
                    236
                } else {
                    0
                });
            }
        });
        main.set_margin_start(236);
        let side = sidebar.downgrade();
        let container = root.downgrade();
        let panes = split.downgrade();
        let prior = Rc::new(Cell::new(false));
        preview.widget().connect_visible_notify(move |panel| {
            let (Some(side), Some(container), Some(panes)) =
                (side.upgrade(), container.upgrade(), panes.upgrade())
            else {
                return;
            };
            if panel.is_visible() {
                prior.set(side.is_visible());
                side.set_visible(false);
                let width = panes.width();
                container.set_visible(width >= 950);
                if width >= 950 {
                    panes.set_position(width - (width * 37 / 100).clamp(360, 580));
                }
            } else {
                container.set_visible(true);
                side.set_visible(prior.get() && !side.has_css_class("drawer"));
            }
        });
        let bar = sidebar.downgrade();
        let pane = main.downgrade();
        let dock = preview.widget().downgrade();
        let area = root.downgrade();
        window.connect_realize(move |w| {
            let dock = dock.clone();
            let area = area.clone();
            let Some(surface) = w.surface() else { return };
            let bar = bar.clone();
            let pane = pane.clone();
            let compact = small.clone();
            surface.connect_layout(move |_, width, _| {
                let (Some(bar), Some(main)) = (bar.upgrade(), pane.upgrade()) else {
                    return;
                };
                let previewing = dock.upgrade().is_some_and(|p| p.is_visible());
                if let Some(area) = area.upgrade() {
                    area.set_visible(!previewing || width >= 950);
                }
                let narrow = width < 980 || previewing;
                if narrow != compact.replace(narrow) {
                    if narrow {
                        bar.add_css_class("drawer");
                    } else {
                        bar.remove_css_class("drawer");
                    }
                    bar.set_visible(!narrow);
                    main.set_margin_start(if narrow { 0 } else { 236 });
                }
            });
        });
        let watch = tx.clone();
        window.connect_is_active_notify(move |w| {
            if w.is_active() {
                emit(&watch, Event::Viewed)
            }
        });
        let page = Page::new(&window, &account, &tx.for_page(1));
        preview.bind_prompt(&page.prompt);
        head.append(&page.header);
        main.append(&page.col);
        foot.append(&page.footer);
        let layout = Rc::new(std::cell::RefCell::new(page.layout.clone()));
        let current = layout.clone();
        let top = header.downgrade();
        let wordmark = brand.downgrade();
        let goal_caption = goal_label.downgrade();
        let compact_remote = remote.compact_button();
        window.connect_realize(move |w| {
            let current = current.clone();
            let top = top.clone();
            let wordmark = wordmark.clone();
            let goal_caption = goal_caption.clone();
            let files = file_tools.clone();
            let remote = compact_remote.clone();
            if let Some(surface) = w.surface() {
                surface.connect_layout(move |_, width, height| {
                    files(width);
                    remote(width < 740);
                    if let Some(wordmark) = wordmark.upgrade() {
                        wordmark.set_visible(width >= 950);
                    }
                    if let Some(label) = goal_caption.upgrade() {
                        label.set_visible(width >= 950 && !label.text().is_empty());
                    }
                    if let Some(top) = top.upgrade() {
                        // The titlebar sets the minimum width of the whole
                        // window, including the tab strip and composer.
                        if width < 820 {
                            top.add_css_class("tight-header");
                            top.set_spacing(2);
                        } else {
                            top.remove_css_class("tight-header");
                            top.set_spacing(if width < 980 { 4 } else { 10 });
                        }
                    }
                    current.borrow()(width, height)
                });
            }
        });
        let sidebar_ref = sidebar.clone();
        toggle.connect_clicked(move |_| sidebar_ref.set_visible(!sidebar_ref.is_visible()));
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (keys, bar, find) = (tx.clone(), sidebar.clone(), search.clone());
        key.connect_key_pressed(move |controller, k, _, mods| {
            if k == gdk::Key::M
                && mods.contains(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
                && controller
                    .widget()
                    .and_downcast::<gtk::Window>()
                    .is_some_and(|window| crate::patch::captures(&window, k))
            {
                return glib::Propagation::Proceed;
            }
            if crate::tabs::shortcut(&keys, 0, k, mods) {
                return glib::Propagation::Stop;
            }
            if mods.contains(gdk::ModifierType::ALT_MASK)
                && !mods.intersects(
                    gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SUPER_MASK,
                )
                && matches!(
                    k,
                    gdk::Key::Left | gdk::Key::Right | gdk::Key::KP_Left | gdk::Key::KP_Right
                )
            {
                // Alt arrows step between questions while answering a form.
                let focus = controller
                    .widget()
                    .and_downcast::<gtk::Window>()
                    .and_then(|window| GtkWindowExt::focus(&window));
                if std::iter::successors(focus, |w| w.parent())
                    .any(|w| w.has_css_class("questions"))
                {
                    return glib::Propagation::Proceed;
                }
                emit(
                    &keys,
                    Event::Travel(matches!(k, gdk::Key::Left | gdk::Key::KP_Left)),
                );
                return glib::Propagation::Stop;
            }
            if matches!(
                k,
                gdk::Key::F1
                    | gdk::Key::F2
                    | gdk::Key::F4
                    | gdk::Key::F6
                    | gdk::Key::F7
                    | gdk::Key::F8
                    | gdk::Key::F9
            ) && !mods.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SHIFT_MASK,
            ) {
                emit(
                    &keys,
                    if k == gdk::Key::F9 {
                        Event::Bookmarks(None)
                    } else if k == gdk::Key::F8 {
                        crate::management::batch::open()
                    } else if k == gdk::Key::F7 {
                        Event::Approvals
                    } else if k == gdk::Key::F6 {
                        Event::SavedPrompts
                    } else if k == gdk::Key::F2 {
                        Event::Dictate
                    } else if k == gdk::Key::F4 {
                        Event::Progress
                    } else {
                        Event::Actions
                    },
                );
                return glib::Propagation::Stop;
            }
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                match k {
                    gdk::Key::Return | gdk::Key::KP_Enter
                        if mods.contains(gdk::ModifierType::SHIFT_MASK) =>
                    {
                        emit(&keys, Event::ExpandDraft)
                    }
                    gdk::Key::period => emit(&keys, Event::Actions),
                    gdk::Key::grave => emit(&keys, Event::Console(crate::console::Action::Open)),
                    gdk::Key::S if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Skills(crate::skill_manager::Action::Open))
                    }
                    gdk::Key::X if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Activity)
                    }
                    gdk::Key::n => emit(&keys, Event::New),
                    gdk::Key::O if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Sections(crate::sections::Action::Open))
                    }
                    gdk::Key::D if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Drafts)
                    }
                    gdk::Key::Tab | gdk::Key::ISO_Left_Tab => emit(
                        &keys,
                        Event::Cycle(mods.contains(gdk::ModifierType::SHIFT_MASK)),
                    ),
                    gdk::Key::p => emit(&keys, Event::ChoosePreview),
                    gdk::Key::I if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Adjust(crate::model_picker::Action::Open))
                    }
                    gdk::Key::J if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::ChatFiles)
                    }
                    gdk::Key::R if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::CodeReview(crate::code_review::Action::Open))
                    }
                    gdk::Key::G if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Goal(crate::goal::Action::Open))
                    }
                    gdk::Key::P if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Stats(crate::stats::Action::Open))
                    }
                    gdk::Key::K if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Board(crate::board::Action::Open))
                    }
                    gdk::Key::Q if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Flow(crate::flow::Action::Open))
                    }
                    gdk::Key::N if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Jump)
                    }
                    gdk::Key::B if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Agents(crate::agents::Action::Open))
                    }
                    gdk::Key::H if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Changes)
                    }
                    gdk::Key::Y if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Memory(crate::chat_memory::Action::Open))
                    }
                    gdk::Key::T if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Terminals(crate::terminals::Action::Open))
                    }
                    gdk::Key::L if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Reconnect)
                    }
                    gdk::Key::A if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::FocusAnswer)
                    }
                    gdk::Key::M if mods.contains(gdk::ModifierType::SHIFT_MASK) => emit(
                        &keys,
                        Event::Tools(crate::tools::Action::Open(crate::tools::Kind::Mcp)),
                    ),
                    gdk::Key::E if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::Explore)
                    }
                    gdk::Key::C if mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                        emit(&keys, Event::BlankCanvas)
                    }
                    gdk::Key::b => bar.set_visible(!bar.is_visible()),
                    gdk::Key::k => {
                        bar.set_visible(true);
                        find.grab_focus();
                    }
                    _ => return glib::Propagation::Proceed,
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(key);
        on(&new, tx, || Event::New);
        on(&refresh, tx, || Event::Refresh);
        on(&more, tx, || Event::More);
        let t = tx.clone();
        search.connect_search_changed(move |_| emit(&t, Event::Search));
        let t = tx.clone();
        list.connect_row_activated(move |_, r| {
            // A refresh can reorder rows while this click is waiting in the event queue.
            if let Some(line) = r.child() {
                emit(&t, Event::Open(line.widget_name().to_string()));
            }
        });
        let ui = Self {
            connection,
            notices,
            window,
            switcher,
            tabs,
            travel,
            back,
            forward,
            list,
            archive,
            recent_filter,
            section_bar,
            section_label,
            search,
            usage,
            preview,
            explore,
            goal,
            goal_label,
            history_search,
            forget,
            import,
            source_info,
            remote,
            sign_in,
            workspaces,
            sidebar,
            account,
            new,
            more,
            head,
            main,
            foot,
            layout,
            page,
        };
        ui.watch_folder();
        ui
    }
    fn watch_folder(&self) {
        let auto = self.folder.downgrade();
        self.workspaces.connect_changed(move |root| {
            if let Some(b) = auto.upgrade()
                && b.has_css_class("auto-folder")
            {
                b.set_tooltip_text(Some(&format!(
                    "New chats use {}. Click to choose a project.",
                    root.display()
                )));
            }
        });
    }
    pub fn mount(&self) {
        for (slot, child) in [
            (&self.head, &self.page.header),
            (&self.main, &self.page.col),
            (&self.foot, &self.page.footer),
        ] {
            if let Some(old) = slot.first_child() {
                slot.remove(&old);
            }
            slot.append(child);
        }
        self.layout.replace(self.page.layout.clone());
        self.preview.bind_prompt(&self.page.prompt);
        if let Some(surface) = self.window.surface() {
            (self.page.layout)(surface.width(), surface.height());
        }
        self.watch_folder();
        if self.sidebar.has_css_class("drawer") {
            self.sidebar.set_visible(false);
        }
    }
    pub fn product(&self, chat: bool) {
        if chat {
            self.switch.set_active(true)
        } else {
            self.code_choice.set_active(true)
        }
        let name = if chat { "chat" } else { "code" };
        if self.hero_name.visible_child_name().as_deref() != Some(name) {
            if self.hero.is_mapped() {
                lever::transition(&self.editor.shell, chat);
            }
            self.hero_name.set_visible_child_name(name);
        }
        self.placeholder.set_text(if chat {
            "Message ChatGPT"
        } else if self.plan.is_active() {
            "What should Codex plan?"
        } else {
            "Ask Codex anything"
        });
        self.meta.set_visible(!chat);
        self.web_bar.set_visible(chat);
        self.codex_tools.set_visible(!chat);
        if !chat {
            self.partial.set_visible(false);
        }
        self.attachments.set_web(chat);
    }
    pub fn project(&self, path: &str) {
        let automatic = path.is_empty();
        let view = gtk::Box::new(H, 7);
        view.append(&crate::icons::icon("folder-symbolic"));
        let p = PathBuf::from(path);
        let name = if automatic {
            "No project"
        } else {
            p.file_name().and_then(|v| v.to_str()).unwrap_or(path)
        };
        let l = label(name, "project-name");
        l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        l.set_max_width_chars(24);
        l.set_hexpand(true);
        l.set_margin_end(56);
        l.set_width_chars(4);
        view.add_css_class("project");
        view.append(&l);
        press::key(&self.folder, &view, Style::Project);
        if automatic {
            self.folder.add_css_class("auto-folder");
            self.folder.set_tooltip_text(Some(&format!(
                "New chats use {}. Click to choose a project.",
                self.workspaces.root().display()
            )));
        } else {
            self.folder.remove_css_class("auto-folder");
            self.folder.set_tooltip_text(Some(path));
        }
    }
    pub fn message(&self, text: &str, error: bool) {
        self.hints.set_visible(text.is_empty());
        self.status.set_text(text);
        self.status
            .set_tooltip_text(if text.is_empty() { None } else { Some(text) });
        self.status.set_visible(!text.is_empty());
        if error {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
    }
    pub fn dismiss_drawer(&self) {
        if self.sidebar.has_css_class("drawer") {
            self.sidebar.set_visible(false);
        }
    }
    pub fn show_sidebar(&self) {
        self.sidebar.set_visible(true)
    }
    pub fn show_chat(&self, show: bool) {
        if self.col.parent().is_some() && self.sidebar.has_css_class("drawer") {
            self.sidebar.set_visible(false);
        }
        self.show_body(show);
    }
    pub fn bottom(&self) {
        self.follow.bottom(&self.history);
    }
    pub fn preserve_view(&self) {
        self.follow.preserve(&self.history);
    }
    pub fn reviewer(&self) -> crate::server::Reviewer {
        if self.review.selected() == 0 {
            crate::server::Reviewer::Automatic
        } else {
            crate::server::Reviewer::Manual
        }
    }
}

impl Page {
    // GTK emits notify::selected for both replacement lists and the final
    // selection. Neither represents a user edit to the saved defaults.
    pub fn set_choice(&self, menu: &gtk::DropDown, names: Option<&[&str]>, selected: u32) {
        let previous = self.setting_choice.replace(true);
        if let Some(names) = names {
            menu.set_model(Some(&gtk::StringList::new(names)));
        }
        menu.set_selected(selected);
        self.setting_choice.set(previous);
    }

    pub fn new(window: &gtk::ApplicationWindow, account: &gtk::Label, tx: &Sender) -> Self {
        let header = gtk::Box::new(H, 8);
        header.set_hexpand(true);
        let title = short("New chat");
        title.add_css_class("title");
        header.append(&title);
        let new_tab = icon("list-add-symbolic", "New tab  ·  Ctrl+T");
        on(&new_tab, tx, || Event::Tab(crate::tabs::Action::New));
        header.append(&new_tab);
        let footer = gtk::Box::new(H, 8);
        footer.add_css_class("footer");
        footer.append(&crate::icons::icon("avatar-default-symbolic"));
        let mirror = label("", "account");
        account
            .bind_property("label", &mirror, "label")
            .sync_create()
            .build();
        account
            .bind_property("tooltip-text", &mirror, "tooltip-text")
            .sync_create()
            .build();
        footer.append(&mirror);
        let hints = short("Ctrl K   Search     Ctrl B   Sidebar     Shift Enter   New line");
        hints.set_xalign(1.0);
        hints.add_css_class("hints");
        footer.append(&hints);
        let col = gtk::Box::new(V, 6);
        col.set_vexpand(true);
        col.set_valign(gtk::Align::Center);
        let hero_body = gtk::Box::new(V, 0);
        hero_body.add_css_class("hero");
        let hero_name = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideUpDown)
            .transition_duration(265)
            .build();
        hero_name.add_named(&label("CODEX", "display"), Some("code"));
        hero_name.add_named(&label("CHATGPT", "display"), Some("chat"));
        hero_body.append(&hero_name);
        let (segments, code_choice, switch) = lever::switcher(tx);
        let launch = gtk::Box::new(H, 12);
        launch.append(&segments);
        let last_chat = gtk::Button::with_label("←  Last chat");
        last_chat.set_visible(false);
        last_chat.add_css_class("last-chat");
        last_chat.set_tooltip_text(Some("Return to the previous Codex chat  ·  Alt ←"));
        on(&last_chat, tx, || Event::Travel(true));
        launch.append(&last_chat);
        hero_body.append(&launch);
        let hero = plate(&hero_body, &hero_body, Style::Hero);
        col.append(&hero);
        let meta = gtk::Box::new(H, 7);
        let folder = gtk::Button::new();
        folder.set_hexpand(true);
        meta.append(&folder);
        let unpin = icon("window-close-symbolic", "Use an automatic workspace");
        unpin.set_visible(false);
        meta.append(&unpin);
        on(&unpin, tx, || Event::Automatic);
        let mode = gtk::DropDown::from_strings(&["Read only", "Workspace write"]);
        mode.set_tooltip_text(Some("Access for this chat. Change it between tasks."));
        meta.append(&plate(&mode, &mode, Style::Field));
        let review = gtk::DropDown::from_strings(&["Auto review", "Ask me"]);
        review.set_tooltip_text(Some("Approve for me · Codex reviews tool access. Local rules cover routine browser actions. Unanswered approvals are deferred after 30 seconds."));
        meta.append(&plate(&review, &review, Style::Field));
        col.append(&meta);
        let web_bar = gtk::Box::new(H, 6);
        web_bar.add_css_class("web-bar");
        web_bar.append(&product_icon(true));
        let chat_notice = short("ChatGPT");
        chat_notice.add_css_class("web-note");
        web_bar.append(&chat_notice);
        let plan_connect = gtk::Button::with_label("Use plan");
        plan_connect.set_tooltip_text(Some(
            "Native ChatGPT · Sign in or use a saved login, then chat without a browser",
        ));
        on(&plan_connect, tx, || Event::Chat(Input::Plan));
        web_bar.append(&plan_connect);
        let profile = gtk::Button::new();
        let profile_caption = label("Profile", "action");
        press::key(&profile, &profile_caption, Style::Key);
        on(&profile, tx, || Event::Chat(Input::PlanProfile));
        profile.set_visible(false);
        web_bar.append(&profile);
        let plan_model = gtk::Button::new();
        let plan_caption = label("Model", "action");
        plan_caption.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        plan_caption.set_max_width_chars(23);
        let model_row = gtk::Box::new(H, 7);
        model_row.append(&plan_caption);
        model_row.append(&label("▾", "action"));
        press::key(&plan_model, &model_row, Style::Key);
        on(&plan_model, tx, || Event::Chat(Input::PlanModel));
        plan_model.set_visible(false);
        web_bar.append(&plan_model);
        let plan_usage =
            gtk::LinkButton::with_label("https://chatgpt.com/settings/usage", "Manage usage");
        plan_usage.set_visible(false);
        web_bar.append(&plan_usage);
        let plan_delete = icon("user-trash-symbolic", "Delete this local chat…");
        plan_delete.set_visible(false);
        on(&plan_delete, tx, || Event::Chat(Input::DeleteLocal));
        web_bar.append(&plan_delete);
        let connect = gtk::Button::with_label("Connect");
        let web_window = gtk::Button::with_label("Hide browser");
        let web_offline = gtk::Button::with_label("Go offline");
        web_offline.set_tooltip_text(Some("Close the temporary browser and keep loaded messages in memory until you clear them, reconnect or quit"));
        let web_refresh = icon("view-refresh-symbolic", "Refresh ChatGPT after signing in");
        let external = icon(
            "web-browser-symbolic",
            "Open this chat in your default browser",
        );
        let disconnect = icon(
            "window-close-symbolic",
            "Disconnect and close the temporary ChatGPT browser",
        );
        on(&connect, tx, || Event::Chat(Input::Connect));
        on(&web_window, tx, || Event::Chat(Input::Window));
        on(&web_offline, tx, || Event::Chat(Input::Offline));
        on(&web_refresh, tx, || Event::Chat(Input::Refresh));
        on(&external, tx, || Event::Chat(Input::External));
        on(&disconnect, tx, || Event::Chat(Input::Disconnect));
        for b in [
            &connect,
            &web_offline,
            &web_window,
            &web_refresh,
            &external,
            &disconnect,
        ] {
            web_bar.append(b);
        }
        web_bar.set_visible(false);
        col.append(&web_bar);
        let older = gtk::Button::with_label("Load earlier messages");
        older.set_halign(gtk::Align::Center);
        older.add_css_class("minor");
        older.set_visible(false);
        let stream = gtk::Box::new(V, 0);
        let goal_summary = crate::goal::Summary::new(tx);
        stream.append(&goal_summary.button);
        stream.append(&older);
        let transcript = gtk::Box::new(V, 0);
        transcript.add_css_class("transcript");
        crate::transcript::quote::mount(&transcript, tx);
        stream.append(&transcript);
        let history = gtk::ScrolledWindow::builder()
            .child(&stream)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        history.set_margin_start(6);
        history.set_margin_end(2);
        history.set_margin_bottom(5);
        history.set_margin_top(3);
        let panel = plate(&history, &transcript, Style::Panel);
        panel.set_visible(false);
        panel.set_vexpand(true);
        let jump = icon("go-down-symbolic", "Jump to latest");
        jump.set_halign(gtk::Align::End);
        jump.set_valign(gtk::Align::End);
        jump.set_margin_bottom(12);
        jump.set_margin_end(20);
        jump.add_css_class("jump");
        jump.set_visible(false);
        panel.add_overlay(&jump);
        col.append(&panel);
        let questions = crate::questions::Questions::new(tx);
        col.append(questions.widget());
        let approvals = gtk::Box::new(V, 5);
        approvals.add_css_class("reviews");
        approvals.set_visible(false);
        col.append(&approvals);
        let flow = crate::flow::Controls::new(tx);
        col.append(&flow.strip);
        let follow = crate::scroll::Follow::mount(&history, &jump);
        crate::text_size::track(&history, &transcript);
        // A full-width preview hides the transcript without changing focus
        // or the scroll position. Recheck unread results when it reappears.
        let watch = tx.clone();
        panel.connect_map(move |_| emit(&watch, Event::Viewed));
        let watch = tx.clone();
        jump.connect_visible_notify(move |b| {
            if !b.property::<bool>("visible") {
                emit(&watch, Event::Viewed)
            }
        });
        let feedback = gtk::Box::new(H, 8);
        feedback.set_margin_start(8);
        let spinner = press::meter();
        spinner.set_visible(false);
        feedback.append(&spinner);
        let progress = crate::progress::Progress::new(&feedback, tx);
        let status = label("", "minor");
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.set_hexpand(true);
        status.set_width_chars(1);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        status.set_selectable(true);
        status.set_visible(false);
        feedback.append(&status);
        footer.append(&feedback);
        let composer = gtk::Box::new(V, 6);
        composer.add_css_class("composer");
        let proposal = crate::plans::Attachment::new(tx);
        composer.append(&proposal.bar);

        let prompt = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .left_margin(6)
            .right_margin(6)
            .top_margin(4)
            .build();
        prompt.add_css_class("prompt");
        let find = crate::find::mount(window, &col, &panel, &history, &transcript, &prompt, &older);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&prompt)
            .min_content_height(28)
            .max_content_height(126)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        crate::text_size::composer(&scroll, &prompt);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        let placeholder = label("Ask Codex anything", "placeholder");
        placeholder.set_can_target(false);
        placeholder.set_margin_start(6);
        placeholder.set_margin_end(38);
        placeholder.set_ellipsize(gtk::pango::EllipsizeMode::End);
        placeholder.set_margin_top(4);
        placeholder.set_valign(gtk::Align::Start);
        overlay.add_overlay(&placeholder);
        let line = gtk::Box::new(V, 6);
        overlay.set_hexpand(true);
        line.append(&overlay);
        composer.append(&line);
        let shell = press::composer_plate(&composer, &prompt);
        col.append(&shell);
        let editor = draft::Editor::new(shell, &composer, &overlay, &scroll, &prompt, tx);
        let tools = gtk::Box::new(H, 6);
        line.append(&tools);
        let codex_tools = gtk::Box::new(H, 6);
        let attachments =
            crate::attachments::Attachments::new(window, &composer, &tools, &prompt, tx);
        tools.append(&codex_tools);
        let browser = gtk::ToggleButton::new();
        let globe = crate::icons::icon("globe");
        press::tool(browser.upcast_ref(), &globe);
        browser.connect_state_flags_changed(move |_, _| globe.queue_draw());
        browser.set_tooltip_text(Some("Browser · Enable before the first send. Auto review allows routine actions. Name the destination when asking to upload an attachment. Sign in and finish checkout yourself."));
        let sender = tx.clone();
        browser.connect_toggled(move |_| emit(&sender, Event::BrowserToggle));
        codex_tools.append(&browser);
        let plan = gtk::ToggleButton::new();
        press::tool(plan.upcast_ref(), &label("Plan", "tool-caption"));
        plan.set_tooltip_text(Some(
            "Plan mode  ·  /plan or /default  ·  /help for commands",
        ));
        let hint = placeholder.clone();
        plan.connect_toggled(move |b| {
            hint.set_text(if b.is_active() {
                "What should Codex plan?"
            } else {
                "Ask Codex anything"
            })
        });
        codex_tools.append(&plan);
        let live_model = gtk::Button::new();
        let live_model_caption = label("Model", "tool-caption");
        press::tool(&live_model, &live_model_caption);
        live_model.set_visible(false);
        on(&live_model, tx, || {
            Event::Adjust(crate::model_picker::Action::Open)
        });
        codex_tools.append(&live_model);
        let model = gtk::DropDown::from_strings(&["Default model"]);
        model.set_tooltip_text(Some("Model"));
        let effort = gtk::DropDown::from_strings(&["Reasoning"]);
        effort.set_tooltip_text(Some("Reasoning effort"));
        flow.selectors.append(&plate(&model, &model, Style::Field));
        flow.selectors
            .append(&plate(&effort, &effort, Style::Field));
        codex_tools.append(&flow.selectors);
        let chat_tip = short(if crate::chat::native::registered() {
            "Native chat  ·  Text only"
        } else {
            "Attached files upload on Send"
        });
        chat_tip.add_css_class("minor");
        chat_tip.set_visible(false);
        let partial = gtk::Button::new();
        press::key(&partial, &label("Partial reply", "action"), Style::Key);
        partial.set_visible(false);
        partial.set_focus_on_click(false);
        partial.set_tooltip_text(Some("Read or copy the interrupted reply. This text is temporary and isn’t sent as chat history."));
        on(&partial, tx, || Event::Chat(Input::Partial));
        tools.append(&partial);
        tools.append(&chat_tip);
        let space = gtk::Box::new(H, 0);
        space.set_hexpand(true);
        tools.append(&space);
        let send = gtk::Button::new();
        let action = label("▷  SEND", "action");
        press::key(&send, &action, Style::Primary);
        send.set_sensitive(false);
        tools.append(&flow.buttons);
        tools.append(&send);
        // Keep the full set of controls in a single header menu on short
        // windows. Reuse the same widgets so a resize never changes a choice.
        let options = gtk::MenuButton::new();
        options.add_css_class("compact-options");
        let name = gtk::Box::new(H, 7);
        name.append(&crate::icons::icon("folder-symbolic"));
        let summary = label("Read only", "minor");
        // Let the compositor shrink a wide window before the next layout
        // signal collapses this caption to the folder icon.
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.append(&summary);
        options.set_child(Some(&name));
        options.set_always_show_arrow(true);
        options.set_tooltip_text(Some("Project, access, review, model and reasoning"));
        options.set_visible(false);
        header.insert_child_after(&options, Some(&new_tab));
        let pop = gtk::Popover::new();
        let fields = gtk::Box::new(V, 8);
        fields.set_width_request(264);
        let contents = gtk::Box::new(V, 8);
        contents.add_css_class("compact-fields");
        contents.append(&fields);
        fields.append(&label("CHAT SETTINGS", "section"));
        let running_model = gtk::Button::new();
        crate::press::key(
            &running_model,
            &label("MODEL & REASONING", "action"),
            Style::Key,
        );
        for property in ["visible", "sensitive"] {
            live_model
                .bind_property(property, &running_model, property)
                .sync_create()
                .build();
        }
        let menu = pop.downgrade();
        running_model.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
        });
        on(&running_model, tx, || {
            Event::Adjust(crate::model_picker::Action::Open)
        });
        contents.append(&running_model);
        let settings_hint = label("", "minor");
        settings_hint.set_width_chars(1);
        settings_hint.set_wrap(true);
        settings_hint.set_visible(false);
        contents.append(&settings_hint);
        pop.set_child(Some(&contents));
        options.set_popover(Some(&pop));
        let sync_label = {
            let (summary, mode, review) =
                (summary.downgrade(), mode.downgrade(), review.downgrade());
            move || {
                if let (Some(summary), Some(mode), Some(review)) =
                    (summary.upgrade(), mode.upgrade(), review.upgrade())
                {
                    let folder = if mode.selected() == 1 {
                        "Write"
                    } else {
                        "Read only"
                    };
                    let reviewer = if review.selected() == 1 {
                        "Ask"
                    } else {
                        "Auto"
                    };
                    summary.set_text(&format!("{folder} · {reviewer}"));
                }
            }
        };
        sync_label();
        for dropdown in [&mode, &review] {
            let update = sync_label.clone();
            dropdown.connect_selected_notify(move |_| update());
        }
        let compact = Rc::new(Cell::new(false));
        let foot = {
            let (foot, status, spinner, compact) = (
                footer.downgrade(),
                status.downgrade(),
                spinner.downgrade(),
                compact.clone(),
            );
            move || {
                if let (Some(f), Some(s), Some(t)) =
                    (foot.upgrade(), status.upgrade(), spinner.upgrade())
                {
                    f.set_visible(
                        !compact.get()
                            || s.property::<bool>("visible")
                            || t.property::<bool>("visible"),
                    );
                }
            }
        };
        let redraw_footer = foot.clone();
        status.connect_visible_notify(move |_| redraw_footer());
        let redraw_footer = foot.clone();
        spinner.connect_visible_notify(move |_| redraw_footer());
        let layout = {
            let header = editor.bar.downgrade();
            // In a single row the tools sit at the bottom of growing drafts.
            // Match their actual height so the resize glyph stays on that axis.
            let expand = editor.button.downgrade();
            let tool_height = gtk::SizeGroup::new(gtk::SizeGroupMode::None);
            tool_height.add_widget(&editor.button);
            tool_height.add_widget(&tools);
            let (win, panel, meta, fields, options, col, hero) = (
                window.downgrade(),
                panel.downgrade(),
                meta.downgrade(),
                fields.downgrade(),
                options.downgrade(),
                col.downgrade(),
                hero.downgrade(),
            );
            let (line, tools, codex, selectors, space, chat_tip) = (
                line.downgrade(),
                tools.downgrade(),
                codex_tools.downgrade(),
                flow.selectors.downgrade(),
                space.downgrade(),
                chat_tip.downgrade(),
            );
            move |height: i32| {
                let (
                    Some(win),
                    Some(panel),
                    Some(meta),
                    Some(fields),
                    Some(options),
                    Some(col),
                    Some(hero),
                    Some(line),
                    Some(tools),
                    Some(codex),
                    Some(selectors),
                    Some(space),
                    Some(chat_tip),
                ) = (
                    win.upgrade(),
                    panel.upgrade(),
                    meta.upgrade(),
                    fields.upgrade(),
                    options.upgrade(),
                    col.upgrade(),
                    hero.upgrade(),
                    line.upgrade(),
                    tools.upgrade(),
                    codex.upgrade(),
                    selectors.upgrade(),
                    space.upgrade(),
                    chat_tip.upgrade(),
                )
                else {
                    return;
                };
                let win = col
                    .root()
                    .and_downcast::<gtk::ApplicationWindow>()
                    .unwrap_or(win);
                let h = if height > 0 {
                    height
                } else {
                    win.surface().map_or(0, |s| s.height())
                };
                let editing = header
                    .upgrade()
                    .is_some_and(|b| b.property::<bool>("visible"));
                let tight = win
                    .surface()
                    .is_some_and(|s| s.width() > 0 && s.width() < 740);
                if tight {
                    col.add_css_class("split-chat");
                } else {
                    col.remove_css_class("split-chat");
                }
                let slim = h > 0
                    && ((h <= 820 || tight) && (editing || panel.property::<bool>("visible"))
                        || h < 520);
                if compact.get() != slim {
                    close_field_popups(meta.upcast_ref());
                    close_field_popups(selectors.upcast_ref());
                }
                line.set_orientation(if slim && !editing { H } else { V });
                space.set_visible(!slim || editing);
                options.set_visible(slim && meta.property::<bool>("visible"));
                chat_tip.set_visible(!slim && !codex.property::<bool>("visible"));
                if col.parent().is_some() {
                    if slim {
                        win.add_css_class("laptop");
                    } else {
                        win.remove_css_class("laptop");
                    }
                }
                if compact.replace(slim) == slim {
                    return;
                }
                if let Some(button) = expand.upgrade() {
                    use gtk::{Align, SizeGroupMode as Size};
                    tool_height.set_mode(if slim { Size::Vertical } else { Size::None });
                    button.set_valign(if slim { Align::End } else { Align::Center });
                }
                if slim {
                    col.remove(&meta);
                    codex.remove(&selectors);
                    meta.set_orientation(V);
                    selectors.set_orientation(V);
                    fields.append(&meta);
                    fields.append(&selectors);
                    col.set_spacing(3);
                    tools.set_spacing(4);
                    tools.set_valign(gtk::Align::End);
                } else {
                    options.popdown();
                    fields.remove(&meta);
                    fields.remove(&selectors);
                    meta.set_orientation(H);
                    selectors.set_orientation(H);
                    col.insert_child_after(&meta, Some(&hero));
                    codex.append(&selectors);
                    col.set_spacing(6);
                    tools.set_spacing(6);
                    tools.set_valign(gtk::Align::Fill);
                }
                foot();
            }
        };
        let change = layout.clone();
        editor.bar.connect_visible_notify(move |_| change(0));
        let change = layout.clone();
        panel.connect_visible_notify(move |_| change(0));
        let change = layout.clone();
        meta.connect_visible_notify(move |_| change(0));
        let change = layout.clone();
        codex_tools.connect_visible_notify(move |_| change(0));

        let caption = summary.downgrade();
        let resize: Layout = Rc::new(move |width, height| {
            if let Some(caption) = caption.upgrade() {
                caption.set_visible(width >= 950);
            }
            layout(height)
        });
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let keys = tx.clone();
        let buffer = prompt.buffer();
        let picker = crate::palette::Picker::new(&prompt, &composer, tx);
        let menu = picker.clone();
        let suggestions =
            crate::suggestions::Suggestions::new(&prompt, &composer, &attachments, tx);
        let completions = suggestions.clone();
        let recall = crate::recall::Recall::new(&prompt);
        let past = recall.clone();
        let bar = editor.bar.downgrade();
        key.connect_key_pressed(move |_, k, _, mods| {
            let expanded = bar.upgrade().is_some_and(|b| b.is_visible());
            if (!expanded && menu.handle(k, mods))
                || completions.handle(k, mods)
                || (!expanded && past.handle(k, mods))
            {
                return glib::Propagation::Stop;
            }
            if k == gdk::Key::Escape && expanded {
                emit(&keys, Event::ExpandDraft);
                return glib::Propagation::Stop;
            }
            if k == gdk::Key::BackSpace && buffer.char_count() == 0 {
                return glib::Propagation::Stop;
            }
            if matches!(k, gdk::Key::Return | gdk::Key::KP_Enter)
                && !mods.contains(gdk::ModifierType::SHIFT_MASK)
            {
                if expanded && !mods.contains(gdk::ModifierType::CONTROL_MASK) {
                    return glib::Propagation::Proceed;
                }
                emit(
                    &keys,
                    if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                        Event::Flow(crate::flow::Action::Queue)
                    } else {
                        Event::Send
                    },
                );
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        prompt.add_controller(key);
        let group = gio::SimpleActionGroup::new();
        let voice = gio::SimpleAction::new("dictate", None);
        let t = tx.clone();
        voice.connect_activate(move |_, _| emit(&t, Event::Dictate));
        group.add_action(&voice);
        prompt.insert_action_group("draft", Some(&group));
        let extra = gio::Menu::new();
        extra.append(Some("Dictate locally…  ·  F2"), Some("draft.dictate"));
        prompt.set_extra_menu(Some(&extra));
        on(&send, tx, || Event::Action);
        on(&older, tx, || Event::Older);
        let t = tx.clone();
        mode.connect_selected_notify(move |access| {
            emit(&t, Event::Access(access.selected() == 1));
        });
        let setting_choice = Rc::new(Cell::new(false));
        for (dropdown, is_model) in [(&model, true), (&effort, false), (&review, false)] {
            let tx = tx.clone();
            let setting = setting_choice.clone();
            dropdown.connect_selected_notify(move |_| {
                if !setting.get() {
                    emit(
                        &tx,
                        if is_model {
                            Event::Model
                        } else {
                            Event::Preferences
                        },
                    );
                }
            });
        }
        let t = tx.clone();
        let place = placeholder.clone();
        prompt.buffer().connect_changed(move |b| {
            place.set_visible(b.char_count() == 0);
            emit(&t, Event::Edit);
        });
        let t = tx.clone();
        folder.connect_clicked(move |button| {
            let dialog = gtk::FileDialog::builder()
                .title("Choose a project folder")
                .build();
            let t = t.clone();
            dialog.select_folder(
                button
                    .root()
                    .and_downcast::<gtk::ApplicationWindow>()
                    .as_ref(),
                None::<&gio::Cancellable>,
                move |result| {
                    if let Ok(file) = result
                        && let Some(path) = file.path()
                    {
                        emit(&t, Event::Folder(path));
                    }
                },
            );
        });

        Self {
            flow,
            hero,
            last_chat,
            panel,
            col,
            action,
            title,
            goal_summary,
            transcript,
            review,
            switch,
            code_choice,
            chat_notice,
            plan_connect,
            profile,
            profile_caption,
            plan_model,
            plan_caption,
            partial,
            plan_usage,
            plan_delete,
            web_external: external,
            chat_tip,
            connect,
            web_window,
            web_offline,
            web_refresh,
            disconnect,
            hero_name,
            placeholder,
            meta,
            web_bar,
            codex_tools,
            approvals,
            questions,
            plan,
            proposal,
            attachments,
            browser,
            unpin,
            follow,
            find,
            hints,
            history,
            older,
            prompt,
            editor,
            recall,
            picker,
            suggestions,
            send,
            setting_choice,
            model,
            live_model,
            live_model_caption,
            settings_hint,
            effort,
            mode,
            folder,
            status,
            spinner,
            progress,
            header,
            footer,
            layout: resize,
        }
    }
}
