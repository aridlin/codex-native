use crate::press::{self, Style, plate};
use crate::{Event, Sender, chat::Input, emit};
use gtk::{
    Orientation::{Horizontal as H, Vertical as V},
    gdk, gio, glib,
    prelude::*,
};
use std::{cell::Cell, path::PathBuf, rc::Rc};

pub struct Ui {
    pub window: gtk::ApplicationWindow,
    pub list: gtk::ListBox,
    pub search: gtk::SearchEntry,
    pub hero: gtk::Overlay,
    pub panel: gtk::Overlay,
    pub col: gtk::Box,
    pub action: gtk::Label,
    pub title: gtk::Label,
    pub transcript: gtk::Box,
    pub review: gtk::DropDown,
    pub usage: crate::usage::Usage,
    pub preview: crate::preview::Preview,
    pub switch: gtk::ToggleButton,
    code_choice: gtk::ToggleButton,
    pub chat_notice: gtk::Label,
    pub connect: gtk::Button,
    pub web_refresh: gtk::Button,
    pub disconnect: gtk::Button,
    pub forget: gtk::Button,
    pub import: gtk::Button,
    pub source_info: gtk::Label,
    hero_name: gtk::Label,
    placeholder: gtk::Label,
    meta: gtk::Box,
    web_bar: gtk::Box,
    codex_tools: gtk::Box,
    pub approvals: gtk::Box,
    pub questions: crate::questions::Questions,
    pub plan: gtk::ToggleButton,
    pub attachments: crate::attachments::Attachments,
    pub remote: crate::remote::Remote,
    pub workspaces: crate::workspaces::Workspaces,
    pub browser: gtk::ToggleButton,
    pub unpin: gtk::Button,
    sidebar: gtk::Box,
    follow: Rc<Cell<bool>>,
    restore: Rc<Cell<Option<(f64, f64)>>>,
    hints: gtk::Label,
    pub history: gtk::ScrolledWindow,
    pub older: gtk::Button,
    pub prompt: gtk::TextView,
    pub send: gtk::Button,
    pub model: gtk::DropDown,
    pub effort: gtk::DropDown,
    pub mode: gtk::DropDown,
    pub folder: gtk::Button,
    pub account: gtk::Label,
    pub status: gtk::Label,
    pub new: gtk::Button,
    pub spinner: gtk::DrawingArea,
    pub more: gtk::Button,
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
    let b = gtk::Button::from_icon_name(name);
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
pub fn content(view: &gtk::TextView) -> String {
    let b = view.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).into()
}
fn on(b: &gtk::Button, tx: &Sender, action: fn() -> Event) {
    let tx = tx.clone();
    b.connect_clicked(move |_| emit(&tx, action()));
}

pub fn product_icon(chat: bool) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.add_css_class("product-icon");
    a.set_content_width(17);
    a.set_content_height(18);
    a.set_valign(gtk::Align::Center);
    a.set_draw_func(move |w, c, _, _| {
        let color = w.color();
        c.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        c.set_line_width(1.55);
        c.set_line_join(gtk::cairo::LineJoin::Round);
        if chat {
            c.move_to(1.5, 4.);
            c.line_to(3.5, 2.);
            c.line_to(15.5, 2.);
            c.line_to(15.5, 11.);
            c.line_to(13.5, 13.);
            c.line_to(7., 13.);
            c.line_to(3., 16.);
            c.line_to(3., 13.);
            c.line_to(1.5, 13.);
            c.close_path();
            let _ = c.stroke();
            for x in [4.5, 7.8, 11.1] {
                c.rectangle(x, 6.8, 1.5, 1.5);
            }
            let _ = c.fill();
        } else {
            c.move_to(2., 4.);
            c.line_to(7., 9.);
            c.line_to(2., 14.);
            c.move_to(8., 13.5);
            c.line_to(15., 13.5);
            let _ = c.stroke();
        }
    });
    a
}
fn switcher(tx: &Sender) -> (gtk::Box, gtk::ToggleButton, gtk::ToggleButton) {
    let row = gtk::Box::new(H, 0);
    row.add_css_class("switcher");
    row.set_halign(gtk::Align::Start);
    let code = gtk::ToggleButton::new();
    let chat = gtk::ToggleButton::new();
    chat.set_group(Some(&code));
    code.set_active(true);
    for (button, is_chat, name) in [(&code, false, "Codex"), (&chat, true, "ChatGPT")] {
        let item = gtk::Box::new(H, 7);
        item.append(&product_icon(is_chat));
        item.append(&label(name, ""));
        button.set_child(Some(&item));
        row.append(button);
    }
    let sender = tx.clone();
    chat.connect_toggled(move |b| emit(&sender, Event::Chat(Input::Switch(b.is_active()))));
    (row, code, chat)
}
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
        css.load_from_string(include_str!("style.css"));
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
        header.append(&label("ARIDLIN", "brand"));
        let toggle = icon("sidebar-show-symbolic", "Toggle sidebar  ·  Ctrl+B");
        header.append(&toggle);
        let title = short("New chat");
        title.add_css_class("title");
        header.append(&title);
        let remote = crate::remote::Remote::new(&window, tx);
        let workspaces = crate::workspaces::Workspaces::new(&window, tx);
        let preview = crate::preview::Preview::new(&window);
        let blank = icon("document-new-symbolic", "Open Canvas  ·  Ctrl+Shift+C");
        let p = preview.clone();
        blank.connect_clicked(move |_| p.reopen());
        header.append(&blank);
        let open = icon("document-open-symbolic", "Preview a file  ·  Ctrl+P");
        on(&open, tx, || Event::ChoosePreview);
        header.append(&open);
        header.append(&workspaces.button);
        header.append(&remote.button);
        let controls = gtk::WindowControls::new(gtk::PackType::End);
        header.append(&controls);
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&plate(&header, &header, Style::Header)));
        window.set_titlebar(Some(&handle));
        let body = gtk::Box::new(V, 0);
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
        let footer = gtk::Box::new(H, 8);
        footer.add_css_class("footer");
        footer.append(&gtk::Image::from_icon_name("avatar-default-symbolic"));
        let account = label("Connecting…", "");
        account.add_css_class("account");
        footer.append(&account);
        let hints = short("Ctrl K   Search     Ctrl B   Sidebar     Shift Enter   New line");
        hints.set_xalign(1.0);
        hints.add_css_class("hints");
        footer.append(&hints);
        body.append(&footer);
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
        row.append(&gtk::Image::from_icon_name("document-edit-symbolic"));
        row.add_css_class("key-inner");
        row.append(&short("NEW CHAT"));
        row.append(&label("＋", ""));
        press::key(&new, &row, Style::Key);
        sidebar.append(&new);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search chats"));
        sidebar.append(&plate(&search, &search, Style::Field));
        let recent = gtk::Box::new(H, 4);
        let caption = label("RECENT", "section");
        caption.set_hexpand(true);
        recent.append(&caption);
        let refresh = icon("view-refresh-symbolic", "Refresh chats");
        refresh.add_css_class("minor");
        let dots = gtk::MenuButton::new();
        dots.set_label("•••");
        dots.add_css_class("dots");
        dots.set_tooltip_text(Some("ChatGPT history and import"));
        let menu = gtk::Popover::new();
        let options = gtk::Box::new(V, 4);
        options.add_css_class("sources");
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
        menu.set_child(Some(&options));
        dots.set_popover(Some(&menu));
        recent.append(&dots);
        recent.append(&refresh);
        sidebar.append(&recent);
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
        root.set_child(Some(&main));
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
        let col = gtk::Box::new(V, 6);
        col.set_vexpand(true);
        col.set_valign(gtk::Align::Center);
        main.append(&col);
        let hero_body = gtk::Box::new(V, 0);
        hero_body.add_css_class("hero");
        let hero_name = label("CODEX", "display");
        hero_body.append(&hero_name);
        let (segments, code_choice, switch) = switcher(tx);
        hero_body.append(&segments);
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
        let auto = folder.downgrade();
        workspaces.connect_changed(move |root| {
            if let Some(b) = auto.upgrade()
                && b.has_css_class("auto-folder")
            {
                b.set_tooltip_text(Some(&format!(
                    "New chats use {}. Click to choose a project.",
                    root.display()
                )));
            }
        });
        let mode = gtk::DropDown::from_strings(&["Read only", "Workspace write"]);
        mode.set_tooltip_text(Some(
            "Sandbox for this chat. Choose before sending the first message.",
        ));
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
        let connect = gtk::Button::with_label("Connect");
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
        on(&web_refresh, tx, || Event::Chat(Input::Refresh));
        on(&external, tx, || Event::Chat(Input::External));
        on(&disconnect, tx, || Event::Chat(Input::Disconnect));
        for b in [&connect, &web_refresh, &external, &disconnect] {
            web_bar.append(b);
        }
        web_bar.set_visible(false);
        col.append(&web_bar);
        let older = gtk::Button::with_label("Load earlier messages");
        older.set_halign(gtk::Align::Center);
        older.add_css_class("minor");
        older.set_visible(false);
        let stream = gtk::Box::new(V, 0);
        stream.append(&older);
        let transcript = gtk::Box::new(V, 0);
        transcript.add_css_class("transcript");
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
        let adj = history.vadjustment();
        let follow = Rc::new(Cell::new(true));
        let restore = Rc::new(Cell::new(None::<(f64, f64)>));
        let pin = follow.clone();
        let arrow = jump.downgrade();
        adj.connect_value_changed(move |a| {
            let gap = a.upper() - a.page_size() - a.value();
            pin.set(gap < 40.);
            if let Some(button) = arrow.upgrade() {
                button.set_visible(gap > 80.);
            }
        });
        let pin = follow.clone();
        let saved = restore.clone();
        adj.connect_changed(move |a| {
            if let Some((height, offset)) = saved.take() {
                a.set_value((offset + a.upper() - height).max(0.));
            } else if pin.get() {
                a.set_value((a.upper() - a.page_size()).max(0.));
            }
        });
        let pin = follow.clone();
        jump.connect_clicked(move |_| {
            pin.set(true);
            adj.set_value((adj.upper() - adj.page_size()).max(0.));
        });
        let feedback = gtk::Box::new(H, 8);
        feedback.set_margin_start(8);
        let spinner = press::meter();
        spinner.set_visible(false);
        feedback.append(&spinner);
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

        let prompt = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .left_margin(6)
            .right_margin(6)
            .top_margin(4)
            .build();
        prompt.add_css_class("prompt");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&prompt)
            .min_content_height(28)
            .max_content_height(126)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        let placeholder = label("Ask Codex anything", "placeholder");
        placeholder.set_can_target(false);
        placeholder.set_margin_start(6);
        placeholder.set_margin_top(4);
        placeholder.set_valign(gtk::Align::Start);
        overlay.add_overlay(&placeholder);
        composer.append(&overlay);
        col.append(&plate(&composer, &prompt, Style::Field));
        let tools = gtk::Box::new(H, 6);
        composer.append(&tools);
        let codex_tools = gtk::Box::new(H, 6);
        tools.append(&codex_tools);
        let attachments =
            crate::attachments::Attachments::new(&window, &composer, &codex_tools, &prompt, tx);
        let browser = gtk::ToggleButton::new();
        let globe = gtk::DrawingArea::new();
        globe.set_content_width(22);
        globe.set_content_height(20);
        globe.set_draw_func(|w, cr, x, y| {
            let dark = w.parent().is_some_and(|b| {
                b.state_flags().intersects(
                    gtk::StateFlags::CHECKED
                        | gtk::StateFlags::PRELIGHT
                        | gtk::StateFlags::FOCUS_VISIBLE,
                )
            });
            if dark {
                cr.set_source_rgb(0.01, 0.11, 0.06);
            } else {
                cr.set_source_rgb(0.53, 0.93, 0.46);
            }
            cr.translate(x as f64 / 2., y as f64 / 2.);
            cr.set_line_width(1.5);
            cr.arc(0., 0., 8., 0., std::f64::consts::TAU);
            cr.move_to(-8., 0.);
            cr.line_to(8., 0.);
            for direction in [-1., 1.] {
                cr.move_to(0., -8.);
                cr.curve_to(direction * 4.8, -5., direction * 4.8, 5., 0., 8.);
            }
            let _ = cr.stroke();
        });
        browser.set_child(Some(&globe));
        browser.connect_state_flags_changed(move |_, _| globe.queue_draw());
        browser.add_css_class("attach-button");
        browser.set_tooltip_text(Some("Browser · Enable before the first send. Auto review allows routine actions. Name the destination when asking to upload an attachment. Sign in and finish checkout yourself."));
        let sender = tx.clone();
        browser.connect_toggled(move |_| emit(&sender, Event::BrowserToggle));
        codex_tools.append(&browser);
        let plan = gtk::ToggleButton::with_label("Plan");
        plan.add_css_class("attach-button");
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
        let model = gtk::DropDown::from_strings(&["Default model"]);
        model.set_tooltip_text(Some("Model"));
        let effort = gtk::DropDown::from_strings(&["Reasoning"]);
        effort.set_tooltip_text(Some("Reasoning effort"));
        codex_tools.append(&plate(&model, &model, Style::Field));
        codex_tools.append(&plate(&effort, &effort, Style::Field));
        let chat_tip = short("Text only  ·  Files stay in Codex");
        chat_tip.add_css_class("minor");
        codex_tools
            .bind_property("visible", &chat_tip, "visible")
            .invert_boolean()
            .sync_create()
            .build();
        tools.append(&chat_tip);
        let space = gtk::Box::new(H, 0);
        space.set_hexpand(true);
        tools.append(&space);
        let send = gtk::Button::new();
        let action = label("▷  SEND", "action");
        press::key(&send, &action, Style::Primary);
        send.set_sensitive(false);
        tools.append(&send);
        let sidebar_ref = sidebar.clone();
        toggle.connect_clicked(move |_| sidebar_ref.set_visible(!sidebar_ref.is_visible()));
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (keys, bar, find) = (tx.clone(), sidebar.clone(), search.clone());
        key.connect_key_pressed(move |_, k, _, mods| {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                match k {
                    gdk::Key::n => emit(&keys, Event::New),
                    gdk::Key::p => emit(&keys, Event::ChoosePreview),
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
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let keys = tx.clone();
        let buffer = prompt.buffer();
        key.connect_key_pressed(move |_, k, _, mods| {
            if k == gdk::Key::BackSpace && buffer.char_count() == 0 {
                return glib::Propagation::Stop;
            }
            if matches!(k, gdk::Key::Return | gdk::Key::KP_Enter)
                && !mods.contains(gdk::ModifierType::SHIFT_MASK)
            {
                emit(&keys, Event::Send);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        prompt.add_controller(key);
        on(&new, tx, || Event::New);
        on(&send, tx, || Event::Action);
        on(&older, tx, || Event::Older);
        on(&refresh, tx, || Event::Refresh);
        on(&more, tx, || Event::More);
        let t = tx.clone();
        search.connect_search_changed(move |_| emit(&t, Event::Search));
        let t = tx.clone();
        list.connect_row_activated(move |_, r| emit(&t, Event::Open(r.index() as usize)));
        let t = tx.clone();
        model.connect_selected_notify(move |_| emit(&t, Event::Model));
        let t = tx.clone();
        let place = placeholder.clone();
        prompt.buffer().connect_changed(move |b| {
            place.set_visible(b.char_count() == 0);
            emit(&t, Event::Edit);
        });
        let win = window.downgrade();
        let t = tx.clone();
        folder.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder()
                .title("Choose a project folder")
                .build();
            let t = t.clone();
            dialog.select_folder(
                win.upgrade().as_ref(),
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
            window,
            list,
            search,
            hero,
            panel,
            col,
            action,
            title,
            transcript,
            review,
            usage,
            preview,
            switch,
            code_choice,
            hero_name,
            meta,
            web_bar,
            chat_notice,
            connect,
            disconnect,
            web_refresh,
            codex_tools,
            placeholder,
            import,
            forget,
            source_info,
            approvals,
            questions,
            plan,
            attachments,
            remote,
            workspaces,
            unpin,
            browser,
            sidebar,
            follow,
            restore,
            hints,
            history,
            older,
            prompt,
            send,
            model,
            effort,
            mode,
            folder,
            account,
            status,
            new,
            spinner,
            more,
        }
    }
    pub fn product(&self, chat: bool) {
        if chat {
            self.switch.set_active(true)
        } else {
            self.code_choice.set_active(true)
        }
        self.hero_name
            .set_text(if chat { "CHATGPT" } else { "CODEX" });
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
    }
    pub fn project(&self, path: &str) {
        let automatic = path.is_empty();
        let view = gtk::Box::new(H, 7);
        view.append(&gtk::Image::from_icon_name("folder-symbolic"));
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
    pub fn show_chat(&self, show: bool) {
        if self.sidebar.has_css_class("drawer") {
            self.sidebar.set_visible(false);
        }
        self.hero.set_visible(!show);
        self.panel.set_visible(show);
        self.col.set_valign(if show {
            gtk::Align::Fill
        } else {
            gtk::Align::Center
        });
    }
    pub fn bottom(&self) {
        self.restore.set(None);
        self.follow.set(true);
        let adj = self.history.vadjustment();
        adj.set_value((adj.upper() - adj.page_size()).max(0.));
    }
    pub fn preserve_view(&self) {
        let adj = self.history.vadjustment();
        self.restore.set(Some((adj.upper(), adj.value())));
        self.follow.set(false);
    }
    pub fn reviewer(&self) -> crate::server::Reviewer {
        if self.review.selected() == 0 {
            crate::server::Reviewer::Automatic
        } else {
            crate::server::Reviewer::Manual
        }
    }
}
