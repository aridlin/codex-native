//! Local delimited text. The text buffer remains authoritative for Source and
//! Edit Copy. The grid only ever displays literal values, including formulas.
pub(super) mod workbook;
use super::{H, Pane, State, V, press, ui};
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
};

const MAX_COLS: usize = 32;
const MAX_ROWS: usize = 20_000;
const MAX_CELLS: usize = 100_000;
const MAX_FIELD: usize = 8192;
type Position = (usize, usize);

#[derive(Clone, Copy, Default)]
struct Selection {
    anchor: Position,
    end: Position,
}

impl Selection {
    fn bounds(&self) -> (Position, Position) {
        let ((r, c), (s, d)) = (self.anchor, self.end);
        ((r.min(s), c.min(d)), (r.max(s), c.max(d)))
    }

    fn contains(&self, (r, c): Position) -> bool {
        let ((top, left), (bottom, right)) = self.bounds();
        (top..=bottom).contains(&r) && (left..=right).contains(&c)
    }

    fn style(&self, label: &gtk::Label, pos: Position) {
        if pos == self.end {
            label.add_css_class("current-cell");
        } else if self.contains(pos) {
            label.add_css_class("in-range");
        }
    }

    fn single(&self) -> bool {
        self.anchor == self.end
    }
}

fn address((r, c): Position) -> String {
    format!("{}{}", letter(c), r + 1)
}

#[derive(Debug)]
struct Field {
    bytes: Range<usize>,
    offset: i32,
}

#[derive(Debug, Default)]
pub(super) struct Table {
    // One copy of decoded fields for both painting and the shared Find bar.
    // Newlines separate cells so a literal match cannot straddle two cells.
    text: String,
    rows: Vec<Vec<Field>>,
    widths: Vec<usize>,
}

pub(super) type Parsed = Result<Table, &'static str>;

pub(super) fn parse(text: &str, ext: &str) -> Option<Parsed> {
    let separator = match ext {
        "csv" => ',',
        "tsv" => '\t',
        _ => return None,
    };
    Some(Table::read(
        text.strip_prefix('\u{feff}').unwrap_or(text),
        separator,
    ))
}

impl Table {
    fn read(source: &str, separator: char) -> Parsed {
        let mut table = Table::default();
        let mut input = source.chars().peekable();
        let (mut count, mut offset) = (0, 0);
        while input.peek().is_some() {
            if table.rows.len() == MAX_ROWS {
                return Err("Over 20,000 rows");
            }
            let mut row = Vec::new();
            loop {
                let col = row.len();
                if col == MAX_COLS {
                    return Err("Over 32 columns");
                }
                if count == MAX_CELLS {
                    return Err("Over 100,000 cells");
                }
                let start = table.text.len();
                if input.next_if_eq(&'"').is_some() {
                    loop {
                        match input.next() {
                            None => return Err("Unclosed quote"),
                            Some('"') if input.next_if_eq(&'"').is_none() => break,
                            Some(c) => table.text.push(c),
                        }
                    }
                } else {
                    while let Some(c) = input.next_if(|&c| c != separator && c != '\n' && c != '\r')
                    {
                        if c == '"' {
                            return Err("Unexpected quote");
                        }
                        table.text.push(c);
                    }
                }
                let bytes = start..table.text.len();
                if bytes.len() > MAX_FIELD {
                    return Err("Cell over 8 KiB");
                }
                let len = table.text[bytes.clone()].chars().count();
                if col == table.widths.len() {
                    table.widths.push(0);
                }
                table.widths[col] = table.widths[col].max(len);
                row.push(Field { bytes, offset });
                offset += len as i32 + 1;
                count += 1;
                table.text.push('\n');
                match input.next() {
                    Some(c) if c == separator => continue,
                    Some('\r') => {
                        input.next_if_eq(&'\n');
                    }
                    Some('\n') | None => (),
                    _ => return Err("Text after closing quote"),
                }
                break;
            }
            table.rows.push(row);
        }
        match table.widths.len() {
            0 => Err("Empty file"),
            1 => Err("No column separator"),
            _ => Ok(table),
        }
    }

    fn value(&self, (row, col): Position) -> &str {
        self.rows[row]
            .get(col)
            .map_or("", |v| &self.text[v.bytes.clone()])
    }

    // Keep an individual value exact. Rectangular selections use quoted TSV
    // so tabs and line breaks stay inside their original cells when pasted.
    fn clipboard(&self, selection: Selection) -> String {
        if selection.single() {
            return self.value(selection.end).to_owned();
        }
        let ((top, left), (bottom, right)) = selection.bounds();
        let mut out = String::new();
        for r in top..=bottom {
            if r != top {
                out.push('\n');
            }
            for c in left..=right {
                if c != left {
                    out.push('\t');
                }
                let text = self.value((r, c));
                if text.contains(['"', '\t', '\n', '\r']) {
                    out.push('"');
                    out.push_str(&text.replace('"', "\"\""));
                    out.push('"');
                } else {
                    out.push_str(text);
                }
            }
        }
        out
    }

    fn location(&self, offset: i32) -> Position {
        let row = self
            .rows
            .partition_point(|r| r[0].offset <= offset)
            .saturating_sub(1);
        let col = self.rows[row]
            .partition_point(|f| f.offset <= offset)
            .saturating_sub(1);
        (row, col)
    }
}

fn letter(col: usize) -> String {
    let suffix = char::from(b'A' + (col % 26) as u8);
    if col < 26 {
        suffix.to_string()
    } else {
        format!("A{suffix}")
    }
}

pub(super) struct Sheet {
    pub header: gtk::Box,
    pub number: Cell<Option<usize>>,
    pane: gtk::Box,
    pub button: gtk::Button,
    label: gtk::Label,
    view: RefCell<Option<Rc<View>>>,
}

impl Sheet {
    pub fn new(parent: &gtk::Box, line: &gtk::Box) -> Self {
        let pane = gtk::Box::new(V, 4);
        let header = gtk::Box::new(H, 6);
        header.set_visible(false);
        pane.set_visible(false);
        parent.append(&pane);
        let label = ui::label("TABLE", "action");
        let button = gtk::Button::new();
        button.add_css_class("markdown-mode");
        button.set_visible(false);
        press::key(&button, &label, press::Style::Key);
        line.append(&button);
        Self {
            header,
            number: Cell::new(None),
            pane,
            button,
            label,
            view: RefCell::default(),
        }
    }

    pub fn clear(&self) {
        self.number.set(None);
        self.header.set_visible(false);
        while let Some(child) = self.header.first_child() {
            self.header.remove(&child);
        }
        self.clear_grid();
    }

    fn clear_grid(&self) {
        self.view.take();
        self.pane.set_visible(false);
        self.button.set_visible(false);
        while let Some(child) = self.pane.first_child() {
            self.pane.remove(&child);
        }
    }

    pub fn active(&self) -> Option<Rc<View>> {
        if self.pane.is_visible() {
            self.view.borrow().clone()
        } else {
            None
        }
    }

    fn describe(&self, table: bool) {
        let tsv = table && self.header.is_visible();
        let hint = if tsv {
            "Show sheet as tab-separated values · Ctrl M"
        } else if table {
            "Show source · Ctrl M"
        } else {
            "Show table · Ctrl M"
        };
        self.label.set_text(if tsv {
            "TSV"
        } else if table {
            "SOURCE"
        } else {
            "TABLE"
        });
        self.button.set_tooltip_text(Some(hint));
        self.button
            .update_property(&[gtk::accessible::Property::Label(hint)]);
    }
}

impl State {
    pub(super) fn install_workbook(self: &Pane, book: workbook::Book, scoped: bool) {
        let labels: Vec<_> = book.iter().map(|(name, _)| name.as_str()).collect();
        let menu = ui::searchable_menu(&labels, "Worksheet");
        menu.set_hexpand(true);
        let header = &self.sheet.header;
        let count = ui::label("", "section");
        count.set_tooltip_text(Some(
            "Values only. Formulas use saved results when available.",
        ));
        header.append(&count);
        let picker = press::plate(&menu, &menu, press::Style::Field);
        picker.set_hexpand(true);
        header.append(&picker);
        let previous = super::icon("go-previous-symbolic", "Previous sheet");
        let next = super::icon("go-next-symbolic", "Next sheet");
        header.append(&previous);
        header.append(&next);
        header.set_visible(true);
        self.copy.set_visible(true);
        self.edit.set_visible(!scoped);

        for (button, step) in [(&previous, -1), (&next, 1)] {
            let weak = menu.downgrade();
            button.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    menu.set_selected(menu.selected().saturating_add_signed(step));
                }
            });
        }
        let tables: Vec<_> = book.into_iter().map(|(_, table)| Rc::new(table)).collect();
        let weak = Rc::downgrade(self);
        let show = move |menu: &gtk::DropDown| {
            let n = menu.selected() as usize;
            let (Some(s), Some(data)) = (weak.upgrade(), tables.get(n)) else {
                return;
            };
            count.set_text(&format!("SHEET {}/{}", n + 1, tables.len()));
            s.sheet.number.set(Some(n + 1));
            previous.set_sensitive(n > 0);
            next.set_sensitive(n + 1 < tables.len());
            s.search.close();
            s.sheet.clear_grid();
            s.set_text(&data.clipboard(Selection {
                anchor: (0, 0),
                end: (data.rows.len() - 1, data.widths.len() - 1),
            }));
            s.show_grid(data.clone(), true);
        };
        show(&menu);
        menu.connect_selected_notify(show);
    }

    fn show_grid(&self, data: Rc<Table>, show: bool) {
        self.sheet
            .view
            .replace(Some(View::new(data, &self.sheet.pane)));
        self.sheet.describe(false);
        self.sheet.button.set_visible(true);
        if show {
            self.toggle_sheet();
        }
    }

    pub(super) fn install_sheet(&self, table: Parsed, line: usize) {
        match table {
            Ok(data) => {
                // Workspace search targets physical source lines, which need
                // not match row numbers when a quoted value contains CR/LF.
                self.show_grid(Rc::new(data), line == 0);
            }
            Err(why) => {
                if line == 0 {
                    self.status(&format!("Source · {why}"));
                } else {
                    self.status(&format!("{} · {why}", self.info.text()));
                }
            }
        }
    }

    pub(super) fn toggle_sheet(&self) {
        let Some(view) = self.sheet.view.borrow().clone() else {
            return;
        };
        self.search.close();
        let show = !self.sheet.pane.is_visible();
        self.sheet.pane.set_visible(show);
        self.sheet.describe(show);
        self.scroll.set_visible(!show);
        if show {
            self.copy.set_tooltip_text(Some("Copy selection · Ctrl C"));
            self.status(&format!(
                "{} rows · {} columns",
                view.data.rows.len(),
                view.data.widths.len()
            ));
            view.focus();
        } else {
            self.copy.set_tooltip_text(Some("Copy text"));
            self.status(if self.sheet.header.is_visible() {
                "TSV · Sheet values"
            } else {
                "UTF-8 · Source"
            });
            self.editor.grab_focus();
        }
    }
}

// GtkColumnView recycles off-screen rows. Keep only the bound labels so that
// selection only needs to update the visible cells and GTK’s overscan area.
pub(super) struct View {
    data: Rc<Table>,
    grid: gtk::ColumnView,
    scroll: gtk::ScrolledWindow,
    address: gtk::Label,
    detail: gtk::Label,
    selection: Cell<Selection>,
    bound: RefCell<HashMap<Position, gtk::Label>>,
}

impl View {
    fn new(data: Rc<Table>, pane: &gtk::Box) -> Rc<Self> {
        let detail = ui::short("");
        detail.set_single_line_mode(true);
        detail.set_selectable(true);
        let address = ui::label("", "cell-address");
        address.set_tooltip_text(Some(
            "Shift + click or Shift + arrows to select a range · Ctrl C to copy",
        ));
        let value = gtk::Box::new(H, 8);
        value.add_css_class("sheet-value");
        value.append(&address);
        value.append(&detail);
        pane.append(&value);
        let rows = gtk::StringList::new(&vec![""; data.rows.len()]);
        let model = gtk::NoSelection::new(Some(rows));
        let grid = gtk::ColumnView::new(None::<gtk::NoSelection>);
        grid.set_reorderable(false);
        grid.add_css_class("table-grid");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            .vexpand(true)
            .hexpand(true)
            .focusable(true)
            .build();
        pane.append(&scroll);
        let view = Rc::new(Self {
            grid,
            scroll,
            address,
            detail,
            data,
            selection: Cell::default(),
            bound: RefCell::default(),
        });
        view.column(None, "#", 62);
        for (i, &chars) in view.data.widths.iter().enumerate() {
            view.column(Some(i), &letter(i), chars.clamp(6, 26) as i32 * 8 + 22);
        }
        view.grid.set_model(Some(&model));
        view.select(Selection::default(), false);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&view);
        keys.connect_key_pressed(move |_, key, _, mods| {
            if let Some(view) = weak.upgrade()
                && view.key(key, mods)
            {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        view.scroll.add_controller(keys);
        view
    }

    fn column(self: &Rc<Self>, col: Option<usize>, title: &str, width: i32) {
        let factory = gtk::SignalListItemFactory::new();
        let owner = Rc::downgrade(self);
        factory.connect_setup(move |_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let cell = ui::short("");
            cell.set_single_line_mode(true);
            if col.is_none() {
                cell.set_xalign(1.);
                cell.add_css_class("row-number");
            }
            let target = item.downgrade();
            let weak = owner.clone();
            let click = gtk::GestureClick::new();
            click.set_button(1);
            click.connect_pressed(move |gesture, _, _, _| {
                if let (Some(v), Some(item)) = (weak.upgrade(), target.upgrade()) {
                    let row = item.position() as usize;
                    let shift = gesture
                        .current_event_state()
                        .contains(gdk::ModifierType::SHIFT_MASK);
                    let end = (row, col.unwrap_or(0));
                    let anchor = if col.is_none() {
                        (row, v.data.widths.len() - 1)
                    } else if shift {
                        v.selection.get().anchor
                    } else {
                        end
                    };
                    v.select(Selection { anchor, end }, true);
                    v.focus();
                }
            });
            cell.add_controller(click);
            item.set_child(Some(&cell));
        });
        let owner = Rc::downgrade(self);
        factory.connect_bind(move |_, obj| {
            let Some(v) = owner.upgrade() else { return };
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let cell = item.child().and_downcast::<gtk::Label>().unwrap();
            let row = item.position() as usize;
            if let Some(col) = col {
                let pos = (row, col);
                let text = v.data.value(pos);
                cell.set_text(&display(text));
                if row == 0 {
                    cell.add_css_class("first-row");
                }
                v.selection.get().style(&cell, pos);
                v.bound.borrow_mut().insert(pos, cell);
            } else {
                cell.set_text(&(row + 1).to_string());
            }
        });
        let owner = Rc::downgrade(self);
        factory.connect_unbind(move |_, obj| {
            if let Some(v) = owner.upgrade()
                && let Some(col) = col
            {
                let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let cell = item.child().and_downcast::<gtk::Label>().unwrap();
                v.bound
                    .borrow_mut()
                    .remove(&(item.position() as usize, col));
                cell.remove_css_class("current-cell");
                cell.remove_css_class("in-range");
                cell.remove_css_class("first-row");
            }
        });
        let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
        column.set_fixed_width(width);
        column.set_resizable(col.is_some());
        column.set_expand(col.is_some());
        self.grid.append_column(&column);
    }

    fn select(&self, selection: Selection, scroll: bool) {
        let (row, col) = selection.end;
        if row >= self.data.rows.len() || col >= self.data.widths.len() {
            return;
        }
        let old = self.selection.replace(selection);
        for (&pos, label) in self.bound.borrow().iter() {
            if old.contains(pos) {
                label.remove_css_class("current-cell");
                label.remove_css_class("in-range");
            }
            selection.style(label, pos);
        }
        let text = self.data.value(selection.end);
        let (first, last) = selection.bounds();
        self.address.set_text(&if selection.single() {
            address(first)
        } else {
            format!("{}:{}", address(first), address(last))
        });
        self.detail.set_text(&display(text));
        self.detail.set_tooltip_text(Some(text));
        if scroll {
            let column = self
                .grid
                .columns()
                .item(if col == 0 { 0 } else { (col + 1) as u32 })
                .and_downcast::<gtk::ColumnViewColumn>();
            self.grid.scroll_to(
                row as u32,
                column.as_ref(),
                gtk::ListScrollFlags::empty(),
                None,
            );
        }
    }

    pub fn focus(&self) {
        self.scroll.grab_focus();
    }

    pub fn index(&self) -> glib::GString {
        self.data.text.as_str().into()
    }

    pub fn reveal(&self, offset: i32) {
        let end = self.data.location(offset);
        self.select(Selection { anchor: end, end }, true);
    }

    pub fn copy(&self) {
        self.grid
            .clipboard()
            .set_text(&self.data.clipboard(self.selection.get()));
    }

    pub fn passage(&self) -> (String, String) {
        (
            self.address.text().to_string(),
            self.data.clipboard(self.selection.get()),
        )
    }

    fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        use gdk::Key;
        if mods.contains(gdk::ModifierType::ALT_MASK) {
            return false;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let current = self.selection.get();
        let (r, c) = current.end;
        let last = self.data.rows.len() - 1;
        let end = self.data.widths.len() - 1;
        let page = (self.scroll.height() / 30).max(1) as usize;
        let pos = match key {
            Key::a if ctrl && !shift => {
                self.select(
                    Selection {
                        anchor: (0, 0),
                        end: (last, end),
                    },
                    false,
                );
                return true;
            }
            Key::c if ctrl && !shift => {
                self.copy();
                return true;
            }
            Key::Home => (if ctrl { 0 } else { r }, 0),
            Key::End => (if ctrl { last } else { r }, end),
            Key::Up => (r.saturating_sub(1), c),
            Key::Down => ((r + 1).min(last), c),
            Key::Left => (r, c.saturating_sub(1)),
            Key::Right => (r, (c + 1).min(end)),
            Key::Page_Up => (r.saturating_sub(page), c),
            Key::Page_Down => ((r + page).min(last), c),
            _ => return false,
        };
        self.select(
            Selection {
                anchor: if shift { current.anchor } else { pos },
                end: pos,
            },
            true,
        );
        true
    }
}

fn display(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], " ↵ ")
        .replace('\t', " ⇥ ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_preserves_quotes_line_endings_spaces_and_blanks() {
        let source =
            "\u{feff}title,notes,extra\r\n\"Gdańsk, PL\",\"\"\"Yes\"\"\r\nnext\", \r\n,,\n";
        let table = parse(source, "csv").unwrap().unwrap();
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.value((0, 0)), "title");
        assert_eq!(table.value((1, 0)), "Gdańsk, PL");
        assert_eq!(table.value((1, 1)), "\"Yes\"\r\nnext");
        assert_eq!(table.value((1, 2)), " ");
        assert_eq!(table.rows[2].len(), 3);
        assert_eq!(table.value((2, 2)), "");
        assert_eq!(display(table.value((1, 1))), "\"Yes\" ↵ next");
    }

    #[test]
    fn tsv_is_literal_and_find_uses_character_offsets() {
        let table = parse(
            "♥\t\"嵐\t2\"\tŁódź\r🙂\t=1+2\thttps://example.invalid\rsingle",
            "tsv",
        )
        .unwrap()
        .unwrap();
        assert_eq!(table.value((0, 1)), "嵐\t2");
        assert_eq!(table.value((1, 1)), "=1+2");
        assert_eq!(table.value((2, 1)), "");
        assert_eq!(table.location(6), (0, 2));
        for (r, row) in table.rows.iter().enumerate() {
            for (c, field) in row.iter().enumerate() {
                let index = table.text[..field.bytes.start].chars().count() as i32;
                assert_eq!(table.location(index), (r, c));
            }
        }
        assert_eq!(
            [letter(0), letter(25), letter(26), letter(31)],
            ["A", "Z", "AA", "AF"]
        );
    }

    #[test]
    fn reversed_ranges_copy_as_quoted_tsv_and_single_cells_copy_verbatim() {
        let table = parse("name,note\nAda,\"a\tb\"\nKai,\"\"\"line\"\"\nnext\"", "csv")
            .unwrap()
            .unwrap();
        let selection = Selection {
            anchor: (2, 1),
            end: (1, 0),
        };
        assert!(selection.contains((1, 1)));
        assert!(!selection.contains((0, 1)));
        let copied = table.clipboard(selection);
        assert_eq!(copied, "Ada\t\"a\tb\"\nKai\t\"\"\"line\"\"\nnext\"");
        assert_eq!(
            table.clipboard(Selection {
                anchor: (2, 1),
                end: (2, 1)
            }),
            "\"line\"\nnext"
        );
    }

    #[test]
    fn malformed_or_unsupported_tables_explain_the_source_fallback() {
        for s in [
            "",
            "single",
            "A;B\nC;D",
            "a,b\n\"no end",
            "a,un\"quoted",
            "a,\"b\"suffix",
        ] {
            assert!(parse(s, "csv").unwrap().is_err(), "{s:?}");
        }
        assert!(parse("a,b", "txt").is_none());
    }

    #[test]
    fn limits_do_not_silently_truncate_rows_fields_or_columns() {
        for s in [
            ",".repeat(MAX_COLS),
            "a,b\n".repeat(MAX_ROWS + 1),
            "a,b,c,d,e,f\n".repeat(MAX_CELLS / 6 + 1),
            format!("a,{}", "x".repeat(MAX_FIELD + 1)),
        ] {
            assert!(parse(&s, "csv").unwrap().unwrap_err().contains("ver"));
        }
        let max = parse(&"a,b,c,d,e\n".repeat(MAX_ROWS), "csv")
            .unwrap()
            .unwrap();
        assert_eq!(max.rows.len(), MAX_ROWS);
        assert_eq!(max.value((MAX_ROWS - 1, 4)), "e");
    }
}
