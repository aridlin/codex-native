//! Chat zoom uses real GTK text layout and stays separate from document zoom.
//! A single adjustment drives loaded chats, newly rendered code and Settings.
use crate::{
    press::{self, Style},
    ui,
};
use gtk::{gdk, glib, prelude::*};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::Duration,
};

const BASE: i32 = 15;
const MIN: i32 = 12;
const MAX: i32 = 24;
thread_local! {
    static SIZE: gtk::Adjustment = gtk::Adjustment::new(load().into(),MIN.into(),MAX.into(),1.,2.,0.);
}

fn path() -> PathBuf {
    glib::user_config_dir().join("codex-native/text-size.json")
}

fn parse(raw: &[u8]) -> Option<i32> {
    let v = serde_json::from_slice::<Value>(raw).ok()?;
    let n = i32::try_from(v["chat"].as_i64()?).ok()?;
    (MIN..=MAX).contains(&n).then_some(n)
}

fn load() -> i32 {
    fs::read(path())
        .ok()
        .and_then(|b| parse(&b))
        .unwrap_or(BASE)
}

fn save(px: i32) -> bool {
    let target = path();
    if fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(target.parent().unwrap())
        .is_err()
    {
        return false;
    }
    glib::file_set_contents_full(
        target,
        json!({"chat":px}).to_string().as_bytes(),
        glib::FileSetContentsFlags::CONSISTENT,
        0o600,
    )
    .is_ok()
}

// Retain the original difference between prose, code and quiet tool details.
// The base size delegates entirely to the existing sheets.
fn style(px: i32) -> String {
    if px == BASE {
        return String::new();
    }
    let code = px - 1;
    let small = (px - 2).max(11);
    let note = (px - 3).max(11);
    format!("
      .main .transcript label.reply, .main .transcript label.user-body,
      .main .composer textview.prompt, .main .composer textview.prompt text,
      .main .composer label.placeholder {{font-size:{px}px;}}
      .main .transcript .code-body, .main .transcript .code-body text,
      .main .transcript label.table-cell, .main .questions label.title,
      .main .questions textview.answer-edit, .main .questions textview.answer-edit text,
      .main .questions .answer-name, .main .questions entry text {{font-size:{code}px;}}
      .main .transcript .command-text, .main .transcript .command-text text,
      .main .transcript label.task-detail, .main .transcript label.review-entry {{font-size:{small}px;}}
      .main .transcript .user-files, .main .questions .answer-option .minor {{font-size:{note}px;}}
    ")
}

fn code_height(lines: i32, px: i32) -> i32 {
    // At 15 px body text the original layout reserves 19 px per code line.
    let advance = ((px - 1) * 19 + 7) / 14;
    lines.clamp(1, 16) * advance + 24
}
pub fn code_view(scroll: &gtk::ScrolledWindow, text: &str) {
    let lines = text.lines().take(16).count() as i32;
    SIZE.with(|size| {
        size.bind_property("value", scroll, "min-content-height")
            .transform_to(move |_, px: f64| Some(code_height(lines, px as i32)))
            .sync_create()
            .build();
    });
}

fn adjust(delta: i32) {
    SIZE.with(|size| {
        size.set_value(if delta == 0 {
            BASE.into()
        } else {
            size.value() + f64::from(delta)
        })
    });
}

fn control(mods: gdk::ModifierType) -> bool {
    use gdk::ModifierType as M;
    mods.contains(M::CONTROL_MASK) && !mods.intersects(M::ALT_MASK | M::SUPER_MASK | M::META_MASK)
}

fn shortcut(k: gdk::Key, mods: gdk::ModifierType) -> Option<i32> {
    if !control(mods) {
        return None;
    }
    match k {
        gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => Some(1),
        gdk::Key::minus | gdk::Key::KP_Subtract => Some(-1),
        gdk::Key::_0 | gdk::Key::KP_0 => Some(0),
        _ => None,
    }
}

fn keys(main: &gtk::Box) {
    let key = gtk::EventControllerKey::new();
    key.set_propagation_phase(gtk::PropagationPhase::Capture);
    key.connect_key_pressed(|_, k, _, mods| {
        let Some(delta) = shortcut(k, mods) else {
            return glib::Propagation::Proceed;
        };
        adjust(delta);
        glib::Propagation::Stop
    });
    main.add_controller(key);
    // Capture before the history viewport. A zoom gesture must not count as
    // scrolling away from the latest message.
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pending = Cell::new(0.);
    scroll.connect_scroll(move |s, _, dy| {
        if !control(s.current_event_state()) {
            pending.set(0.);
            return glib::Propagation::Proceed;
        }
        let delta = if s.unit() == gdk::ScrollUnit::Surface {
            dy / 48.
        } else {
            dy
        };
        let n = delta + pending.get();
        if n.abs() >= 0.99 {
            adjust(if n < 0. { 1 } else { -1 });
            pending.set(0.);
        } else {
            pending.set(n);
        }
        glib::Propagation::Stop
    });
    main.add_controller(scroll);
}

pub fn mount(root: &gtk::Overlay, main: &gtk::Box) {
    keys(main);
    let label = ui::label("", "action");
    label.set_margin_top(7);
    label.set_margin_bottom(7);
    let toast = press::plate(&label, &label, Style::Key);
    toast.set_halign(gtk::Align::Center);
    toast.set_valign(gtk::Align::Start);
    toast.set_margin_top(15);
    toast.set_can_target(false);
    toast.set_visible(false);
    toast.set_accessible_role(gtk::AccessibleRole::Status);
    root.add_overlay(&toast);
    let css = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &main.display(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 12,
    );
    SIZE.with(|size| {
        css.load_from_string(&style(size.value() as i32));
        let timer = std::rc::Rc::new(RefCell::new(None::<glib::SourceId>));
        let weak = toast.downgrade();
        let label = label.downgrade();
        size.connect_value_changed(move |size| {
            let px = size.value() as i32;
            css.load_from_string(&style(px));
            let saved = save(px);
            let (Some(label), Some(toast)) = (label.upgrade(), weak.upgrade()) else {
                return;
            };
            let suffix = if saved { "" } else { "  ·  Save failed" };
            label.set_text(&format!("CHAT   /   {px} px{suffix}"));
            toast.set_visible(true);
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            let weak = weak.clone();
            let slot = timer.clone();
            timer.replace(Some(glib::timeout_add_local_once(
                Duration::from_millis(1150),
                move || {
                    slot.take();
                    if let Some(toast) = weak.upgrade() {
                        toast.set_visible(false);
                    }
                },
            )));
        });
    });
}

// Preserve the first visible message and the fraction scrolled through it.
// Follow already pins the bottom during GTK reallocation. Leave that case
// alone, including when a short chat starts to overflow at a larger size.
fn anchor(history: &gtk::ScrolledWindow, transcript: &gtk::Box) {
    if !history.is_mapped() {
        return;
    }
    let adj = history.vadjustment();
    if adj.upper() - adj.page_size() - adj.value() <= 2. {
        return;
    }
    let Some(document) = transcript.parent() else {
        return;
    };
    let mut row = transcript.first_child();
    while let Some(w) = row {
        row = w.next_sibling();
        let Some(rect) = w.compute_bounds(&document) else {
            continue;
        };
        let y = rect.y() - adj.value() as f32;
        if !w.is_mapped() || rect.height() < 1. || y + rect.height() <= 0. {
            continue;
        }
        let frac = (-y / rect.height()).max(0.);
        let gap = y.max(0.);
        let row = w.downgrade();
        let doc = document.downgrade();
        // GTK updates adjustments and transforms separately during reflow.
        // Wait for allocation, then use document coordinates to avoid drift.
        let first = Cell::new(true);
        history.add_tick_callback(move |area, _| {
            if first.replace(false) {
                return glib::ControlFlow::Continue;
            }
            if let (Some(row), Some(doc)) = (row.upgrade(), doc.upgrade())
                && row.is_mapped()
                && let Some(bounds) = row.compute_bounds(&doc)
            {
                let top = bounds.y() + frac * bounds.height() - gap;
                area.vadjustment().set_value(f64::from(top.round()));
            }
            glib::ControlFlow::Break
        });
        break;
    }
}

// GTK can animate to the pre-resize cursor position and leave the old page
// size in place. Reconcile after allocation. Only follow the cursor after
// edits so reflow doesn't pull a reader to the end of a long draft.
fn settle_composer(view: &gtk::TextView, edited: bool) {
    let first = Cell::new(true);
    view.add_tick_callback(move |view, _| {
        if first.replace(false) {
            return glib::ControlFlow::Continue;
        }
        let page = f64::from(view.visible_rect().height());
        if let Some(adj) = view.vadjustment()
            && page > 0.
        {
            if page != adj.page_size() {
                adj.set_page_size(page);
            }
            let b = view.buffer();
            if adj.upper() <= page {
                adj.set_value(0.);
            } else if edited && !b.has_selection() {
                let cursor = view.iter_location(&b.iter_at_mark(&b.get_insert()));
                let top = f64::from(cursor.y());
                let bottom =
                    top + f64::from(cursor.height() + view.top_margin() + view.bottom_margin());
                adj.set_value(adj.value().min(top).max(bottom - page));
            }
        }
        glib::ControlFlow::Break
    });
}

// The text view learns its wrapped height only after the new font and width
// have reached GTK. A draft can acquire extra lines without a buffer edit.
pub fn composer(scroll: &gtk::ScrolledWindow, view: &gtk::TextView) {
    view.set_bottom_margin(4);
    let area = scroll.downgrade();
    let input = view.downgrade();
    let queued = std::rc::Rc::new(Cell::new(false));
    let dirty = std::rc::Rc::new(Cell::new(false));
    let changed = dirty.clone();
    let fit = move || {
        if queued.replace(true) {
            return;
        }
        let (queued, area, input) = (queued.clone(), area.clone(), input.clone());
        let dirty = dirty.clone();
        glib::idle_add_local_once(move || {
            queued.set(false);
            let (Some(scroll), Some(view)) = (area.upgrade(), input.upgrade()) else {
                return;
            };
            if view.width() <= 0 || !view.is_mapped() {
                return;
            }
            let b = view.buffer();
            let height = if b.line_count() >= 9 || b.char_count() > 4096 {
                126
            } else {
                let (top, line) = view.line_yrange(&b.end_iter());
                (top + line + view.top_margin() + view.bottom_margin()).clamp(28, 126)
            };
            let edited = dirty.replace(false);
            let resized = scroll.min_content_height() != height;
            if resized {
                scroll.set_min_content_height(height);
            }
            if resized || edited && height == 126 {
                settle_composer(&view, edited);
            }
        });
    };
    let measure = fit.clone();
    scroll
        .hadjustment()
        .connect_page_size_notify(move |_| measure());
    let measure = fit.clone();
    scroll
        .vadjustment()
        .connect_upper_notify(move |_| measure());
    let measure = fit.clone();
    view.buffer().connect_changed(move |_| {
        changed.set(true);
        measure();
    });
    let measure = fit.clone();
    view.connect_map(move |_| measure());
    observe(scroll, fit);
}

fn observe(scroll: &gtk::ScrolledWindow, apply: impl Fn() + 'static) {
    SIZE.with(|size| {
        let id = size.connect_value_changed(move |_| apply());
        let owner = size.clone();
        let signal = RefCell::new(Some(id));
        scroll.connect_destroy(move |_| {
            if let Some(id) = signal.take() {
                owner.disconnect(id);
            }
        });
    });
}

pub fn track(history: &gtk::ScrolledWindow, transcript: &gtk::Box) {
    let weak = history.downgrade();
    let rows = transcript.downgrade();
    observe(history, move || {
        if let (Some(history), Some(rows)) = (weak.upgrade(), rows.upgrade()) {
            anchor(&history, &rows);
        }
    });
}

pub fn controls(body: &gtk::Box) {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.set_margin_top(8);
    let name = ui::label("CHAT TEXT", "section");
    name.set_hexpand(true);
    line.append(&name);
    let number = ui::label("", "title");
    number.set_width_chars(5);
    number.set_xalign(0.5);
    let hint = ui::label("Ctrl + / − or Ctrl scroll   ·   Ctrl 0 to reset", "minor");
    let refresh = |l: &gtk::Label| {
        let px = SIZE.with(|size| size.value() as i32);
        l.set_text(&format!("{px} px"));
    };
    refresh(&number);
    for (delta, title, tip) in [
        (-1, "−", "Smaller chat text"),
        (1, "+", "Larger chat text"),
        (0, "Reset", "Reset chat text to 15 px"),
    ] {
        if delta == 1 {
            line.append(&number);
        }
        let button = crate::questions::action(title, Style::Key);
        button.update_property(&[gtk::accessible::Property::Label(tip)]);
        button.set_tooltip_text(Some(tip));
        let current = number.clone();
        let feedback = hint.clone();
        button.connect_clicked(move |_| {
            adjust(delta);
            refresh(&current);
            if load() != SIZE.with(|s| s.value() as i32) {
                feedback.set_text("Could not save your text size.");
                feedback.add_css_class("error");
            } else {
                feedback.set_text("Changes apply immediately. Ctrl 0 resets to 15 px.");
                feedback.remove_css_class("error");
            }
        });
        line.append(&button);
    }
    body.append(&line);
    body.append(&hint);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persisted_size_is_a_supported_integer() {
        for n in MIN..=MAX {
            let text = json!({"chat":n}).to_string();
            assert_eq!(parse(text.as_bytes()), Some(n));
        }
        for v in [
            json!({"chat":11}),
            json!({"chat":25}),
            json!({"chat":12.5}),
            json!({"chat":"15"}),
            json!({}),
        ] {
            assert_eq!(parse(v.to_string().as_bytes()), None);
        }
    }
    #[test]
    fn chat_controls_leave_plain_keys_and_system_combinations_alone() {
        use gdk::Key as K;
        use gdk::ModifierType as M;
        for key in [
            K::equal,
            K::plus,
            K::KP_Add,
            K::minus,
            K::KP_Subtract,
            K::_0,
            K::KP_0,
        ] {
            assert!(shortcut(key, M::empty()).is_none());
            assert!(shortcut(key, M::CONTROL_MASK | M::ALT_MASK).is_none());
        }
        assert_eq!(shortcut(K::plus, M::CONTROL_MASK | M::SHIFT_MASK), Some(1));
        assert_eq!(shortcut(K::KP_Subtract, M::CONTROL_MASK), Some(-1));
        assert_eq!(shortcut(K::_0, M::CONTROL_MASK), Some(0));
    }
    #[test]
    fn code_views_keep_a_bounded_dynamic_height() {
        assert_eq!(code_height(0, BASE), 43);
        assert_eq!(code_height(16, BASE), 16 * 19 + 24);
        assert_eq!(code_height(30, MAX), code_height(16, MAX));
        for n in MIN..MAX {
            assert!(code_height(3, n + 1) > code_height(3, n));
        }
    }
}
