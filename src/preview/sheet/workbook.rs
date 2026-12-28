//! Value-only workbook previews. Read a few bounded XML parts from the already
//! open descriptor. No macro, formula, link or external reference is resolved.
pub(in crate::preview) mod xml;
use super::{Field, MAX_CELLS, MAX_COLS, MAX_FIELD, MAX_ROWS, Table};
use crate::preview::{MB, TEXT_MAX, entities, pdf, run};
use std::{collections::HashMap, fs::File, time::Instant};
use xml::Event::*;

pub(crate) type Book = Vec<(String, Table)>;
type Result<T> = std::result::Result<T, &'static str>;
const MAX_SHEETS: usize = 16;
const LARGE: &str = "Workbook exceeds preview limits.";
const WIDE: &str = "Over 32 columns of worksheet data.";
const TALL: &str = "Over 20,000 rows of worksheet data.";
const FIELD: &str = "Worksheet cell exceeds 8 KiB.";
const INVALID: &str = "Invalid workbook data.";

struct Archive<'a> {
    file: &'a mut File,
    start: Instant,
    remaining: usize,
}

impl Archive<'_> {
    fn part(&mut self, name: &str) -> Result<Vec<u8>> {
        if self.start.elapsed().as_secs() >= 15 {
            return Err("Spreadsheet preview timed out.");
        }
        let bytes = run(
            self.file,
            "/usr/bin/unzip",
            &["-p", "/proc/self/fd/0", name],
            self.remaining.min(8 * MB),
        )
        .map_err(|_| "Check unzip and use an unlocked workbook with XML parts up to 8 MiB.")?;
        self.remaining -= bytes.len();
        Ok(bytes)
    }
}

pub(crate) fn load(file: &mut File, ods: bool) -> std::result::Result<Book, String> {
    let identity = pdf::Version::from(&file.metadata().map_err(|e| e.to_string())?);
    let mut archive = Archive {
        file,
        start: Instant::now(),
        remaining: 24 * MB,
    };
    let book = if ods {
        parse_ods(&archive.part("content.xml")?)
    } else {
        xlsx(&mut archive)
    }?;
    if identity != pdf::Version::from(&file.metadata().map_err(|e| e.to_string())?) {
        return Err("Workbook changed. Reopen it to refresh.".into());
    }
    if book.is_empty() {
        return Err("No worksheets found.".into());
    }
    Ok(book)
}

fn sheet_name(name: Option<String>) -> Result<String> {
    name.filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(char::is_control))
        .ok_or("Missing or invalid worksheet name.")
}

#[derive(Default)]
struct Rows {
    table: Table,
    fields: Vec<String>,
    cells: usize,
    offset: i32,
}
impl Rows {
    fn put(&mut self, column: usize, value: String, copies: usize) -> Result<()> {
        // Office writers often encode thousands of trailing empty cells.
        // Leave gaps sparse until another value gives them meaning.
        if value.is_empty() {
            return Ok(());
        }
        let end = column.checked_add(copies).ok_or(WIDE)?;
        if end > MAX_COLS {
            return Err(WIDE);
        }
        if value.len() > MAX_FIELD {
            return Err(FIELD);
        }
        if column < self.fields.len() || copies == 0 {
            return Err(INVALID);
        }
        self.fields.resize(column, String::new());
        self.fields.resize(end, value);
        Ok(())
    }

    fn flush(&mut self, index: usize, copies: usize) -> Result<()> {
        if self.fields.is_empty() {
            return Ok(());
        }
        let end = index.checked_add(copies).ok_or(TALL)?;
        if end > MAX_ROWS {
            return Err(TALL);
        }
        if index < self.table.rows.len() || copies == 0 {
            return Err(INVALID);
        }
        while self.table.rows.len() < end {
            let contents = if self.table.rows.len() < index {
                &[String::new()][..]
            } else {
                &self.fields[..]
            };
            self.cells += contents.len();
            if self.cells > MAX_CELLS {
                return Err("Over 100,000 cells in a worksheet.");
            }
            let mut row = Vec::with_capacity(contents.len());
            for (col, value) in contents.iter().enumerate() {
                let t = &mut self.table;
                let start = t.text.len();
                if start + value.len() + 1 > TEXT_MAX {
                    return Err("Worksheet exceeds 512 KiB of values.");
                }
                t.text.push_str(value);
                row.push(Field {
                    bytes: start..t.text.len(),
                    offset: self.offset,
                });
                t.text.push('\n');
                let length = value.chars().count();
                self.offset += (length + 1) as i32;
                if col == t.widths.len() {
                    t.widths.push(0);
                }
                t.widths[col] = t.widths[col].max(length);
            }
            self.table.rows.push(row);
        }
        self.fields.clear();
        Ok(())
    }

    fn finish(mut self) -> Result<Table> {
        if self.table.rows.is_empty() {
            self.fields.push(String::new());
            self.flush(0, 1)?;
        }
        Ok(self.table)
    }
}

fn repeat(attr: Option<String>) -> Result<usize> {
    attr.map_or(Ok(1), |v| v.parse().ok().filter(|n| *n > 0).ok_or(INVALID))
}

fn parse_ods(bytes: &[u8]) -> Result<Book> {
    let mut book = Vec::new();
    let mut rows = Rows::default();
    let mut sheet = None;
    let (mut r, mut c, mut height, mut width) = (0usize, 0usize, 1usize, 1usize);
    let (mut cell, mut text, mut paragraph, mut note) = (false, String::new(), false, false);
    let mut fallback = String::new();
    xml::read(bytes, |event| {
        match event {
            Start("table", a) => {
                if sheet.is_some() || book.len() == MAX_SHEETS {
                    return Err("Up to 16 worksheets are supported.");
                }
                sheet = Some(sheet_name(a.get("name"))?);
                r = 0;
            }
            End("table") => book.push((
                sheet.take().ok_or(INVALID)?,
                std::mem::take(&mut rows).finish()?,
            )),
            _ if sheet.is_none() => (),
            Start("table-row", a) => {
                height = repeat(a.get("number-rows-repeated"))?;
                c = 0;
            }
            End("table-row") => {
                rows.flush(r, height)?;
                r = r.checked_add(height).ok_or(TALL)?;
            }
            Start("table-cell" | "covered-table-cell", a) => {
                width = repeat(a.get("number-columns-repeated"))?;
                cell = true;
                text.clear();
                fallback = [
                    "string-value",
                    "value",
                    "boolean-value",
                    "date-value",
                    "time-value",
                    "formula",
                ]
                .into_iter()
                .find_map(|k| a.get(k))
                .unwrap_or_default();
            }
            End("table-cell" | "covered-table-cell") => {
                let value = if text.is_empty() {
                    std::mem::take(&mut fallback)
                } else {
                    std::mem::take(&mut text)
                };
                rows.put(c, value, width)?;
                c = c.checked_add(width).ok_or(WIDE)?;
                cell = false;
            }
            _ if !cell => (),
            Start("annotation", _) => note = true,
            End("annotation") => note = false,
            _ if note => (),
            Start("p", _) => {
                if !text.is_empty() {
                    text.push('\n');
                }
                paragraph = true;
            }
            End("p") => paragraph = false,
            Start("tab", _) if paragraph => text.push('\t'),
            Start("line-break", _) if paragraph => text.push('\n'),
            Start("s", a) if paragraph => {
                let n = repeat(a.get("c"))?;
                if n > MAX_FIELD - text.len() {
                    return Err(FIELD);
                }
                text.extend(std::iter::repeat_n(' ', n));
            }
            Text(s) if paragraph => entities(s, &mut text),
            _ => (),
        }
        if text.len() > MAX_FIELD {
            return Err(FIELD);
        }
        Ok(())
    })?;
    Ok(book)
}

fn worksheet_part(target: &str) -> Option<String> {
    // Unzip treats names as patterns. Accept only simple worksheet members,
    // never arbitrary targets from the document's relationship list.
    let target = target.strip_prefix("/xl/").unwrap_or(target);
    let stem = target.strip_prefix("worksheets/")?.strip_suffix(".xml")?;
    (!stem.is_empty()
        && stem.len() <= 128
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then(|| format!("xl/{target}"))
}

fn xlsx(archive: &mut Archive<'_>) -> Result<Book> {
    let mut relations = HashMap::new();
    xml::read(&archive.part("xl/_rels/workbook.xml.rels")?, |event| {
        if let Start("Relationship", a) = event
            && a.get("TargetMode").is_none_or(|v| v == "Internal")
            && let Some(part) = a.get("Target").and_then(|v| worksheet_part(&v))
        {
            if relations.len() >= 256 {
                return Err(LARGE);
            }
            relations.insert(a.get("Id").ok_or(INVALID)?, part);
        }
        Ok(())
    })?;
    let mut names = Vec::new();
    xml::read(&archive.part("xl/workbook.xml")?, |event| {
        if let Start("sheet", a) = event {
            if names.len() == MAX_SHEETS {
                return Err("Up to 16 worksheets are supported.");
            }
            let name = sheet_name(a.get("name"))?;
            let part = relations
                .get(&a.get("id").ok_or(INVALID)?)
                .ok_or("Unsupported worksheet reference.")?;
            names.push((name, part));
        }
        Ok(())
    })?;
    let mut strings = None;
    let mut book = Vec::new();
    for (name, part) in names {
        let bytes = archive.part(part)?;
        let table = parse_xlsx(&bytes, |n| {
            if strings.is_none() {
                strings = Some(shared(&archive.part("xl/sharedStrings.xml")?)?);
            }
            strings
                .as_ref()
                .and_then(|s| s.get(n))
                .cloned()
                .ok_or("Invalid worksheet string reference.")
        })?;
        book.push((name, table));
    }
    Ok(book)
}

fn shared(bytes: &[u8]) -> Result<Vec<String>> {
    let (mut strings, mut value, mut text, mut phonetic) =
        (Vec::new(), String::new(), false, false);
    xml::read(bytes, |event| {
        match event {
            Start("rPh", _) => phonetic = true,
            End("rPh") => phonetic = false,
            Start("t", _) => text = !phonetic,
            End("t") => text = false,
            Text(t) if text => entities(t, &mut value),
            End("si") => {
                if strings.len() == MAX_CELLS {
                    return Err(LARGE);
                }
                strings.push(std::mem::take(&mut value));
            }
            _ => (),
        }
        if value.len() > MAX_FIELD {
            return Err(FIELD);
        }
        Ok(())
    })?;
    Ok(strings)
}

fn column(reference: &str) -> Result<usize> {
    let mut n = 0;
    for b in reference.bytes().take_while(u8::is_ascii_alphabetic) {
        n = n * 26 + usize::from(b.to_ascii_uppercase() - b'A' + 1);
        if n > 16_384 {
            return Err(WIDE);
        }
    }
    n.checked_sub(1).ok_or(INVALID)
}

fn parse_xlsx(bytes: &[u8], mut lookup: impl FnMut(usize) -> Result<String>) -> Result<Table> {
    let mut rows = Rows::default();
    let (mut r, mut c) = (0usize, 0usize);
    let (mut value, mut formula, mut kind) = (String::new(), String::new(), String::new());
    let (mut data, mut cell, mut capture) = (false, false, "");
    xml::read(bytes, |event| {
        match event {
            Start("sheetData", _) => data = true,
            End("sheetData") => data = false,
            _ if !data => (),
            Start("row", a) => {
                if let Some(row) = a.get("r") {
                    r = repeat(Some(row))? - 1;
                }
                c = 0;
            }
            End("row") => {
                rows.flush(r, 1)?;
                r = r.checked_add(1).ok_or(TALL)?;
            }
            Start("c", a) => {
                if let Some(reference) = a.get("r") {
                    c = column(&reference)?;
                }
                kind = a.get("t").unwrap_or_default();
                value.clear();
                formula.clear();
                cell = true;
            }
            End("c") => {
                let displayed = match kind.as_str() {
                    "s" if !value.is_empty() => lookup(value.parse().map_err(|_| INVALID)?)?,
                    "b" if value == "1" => "TRUE".to_owned(),
                    "b" if value == "0" => "FALSE".to_owned(),
                    _ if value.is_empty() && !formula.is_empty() => format!("={formula}"),
                    _ => std::mem::take(&mut value),
                };
                rows.put(c, displayed, 1)?;
                cell = false;
                c += 1;
            }
            _ if !cell => (),
            Start("t" | "v", _) => capture = "value",
            Start("f", _) => capture = "formula",
            End("t" | "v" | "f") => capture = "",
            Text(s) if capture == "value" => entities(s, &mut value),
            Text(s) if capture == "formula" => entities(s, &mut formula),
            _ => (),
        }
        if value.len() > MAX_FIELD || formula.len() > MAX_FIELD {
            return Err(FIELD);
        }
        Ok(())
    })?;
    rows.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worksheet_paths_are_literal_local_members() {
        for name in ["worksheets/sheet1.xml", "/xl/worksheets/sheet1.xml"] {
            assert_eq!(
                worksheet_part(name).as_deref(),
                Some("xl/worksheets/sheet1.xml")
            );
        }
        for name in [
            "../workbook.xml",
            "https://example.invalid/sheet.xml",
            "worksheets/*.xml",
            "worksheets/x[1].xml",
            "worksheets/x?.xml",
        ] {
            assert_eq!(worksheet_part(name), None);
        }
    }

    #[test]
    fn xlsx_rich_text_and_sparse_values_stay_at_their_addresses() {
        let strings = shared(br#"<sst><si><r><t>Oak </t></r><r><t>&amp; ash</t></r><rPh><t>extra</t></rPh></si></sst>"#).unwrap();
        let data = br#"<?xml version='1.0'?><s:worksheet><s:sheetData>
            <s:row r='2'><s:c r='B2' t='s'><s:v>0</s:v></s:c>
            <s:c r='D2' t='inlineStr'><s:is><s:t>&#x141;&gt;</s:t></s:is></s:c></s:row>
            <s:row r='4'><s:c><s:f>SUM(A1:A3)</s:f><s:v>12</s:v></s:c><s:c><s:f>1+2</s:f></s:c><s:c t='b'><s:v>1</s:v></s:c></s:row>
        </s:sheetData></s:worksheet>"#;
        let table = parse_xlsx(data, |n| Ok(strings[n].clone())).unwrap();
        assert_eq!(table.rows.len(), 4);
        assert_eq!(table.value((0, 0)), "");
        assert_eq!(table.value((1, 1)), "Oak & ash");
        assert_eq!(table.value((1, 3)), "Ł>");
        assert_eq!(table.location(table.rows[1][3].offset), (1, 3));
        assert_eq!(table.value((3, 0)), "12");
        assert_eq!(table.value((3, 1)), "=1+2");
        assert_eq!(table.value((3, 2)), "TRUE");
    }

    #[test]
    fn ods_repeated_values_and_trailing_empty_rows() {
        let book = parse_ods(br#"<root><table:table table:name="A &amp; B">
          <table:table-row table:number-rows-repeated="2">
          <table:table-cell table:number-columns-repeated="3"/>
          <table:table-cell table:number-columns-repeated="2"><text:p>One<text:s text:c="2"/>two</text:p><text:p>Next</text:p></table:table-cell>
          <table:table-cell table:number-columns-repeated="16379"/></table:table-row>
          <table:table-row table:number-rows-repeated="1048574"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
          </table:table><table:table table:name='B'><table:table-row><table:table-cell office:value='2'/></table:table-row></table:table></root>"#).unwrap();
        assert_eq!(book.len(), 2);
        assert_eq!(book[0].0, "A & B");
        assert_eq!(book[0].1.rows.len(), 2);
        assert_eq!(book[0].1.value((1, 4)), "One  two\nNext");
        assert_eq!(book[1].1.value((0, 0)), "2");
    }

    #[test]
    fn invalid_or_excessive_expansions_fail_before_allocation() {
        assert!(parse_ods(b"<!DOCTYPE doc><a/>").is_err());
        assert!(parse_ods(b"<root></oops>").is_err());
        assert_eq!(parse_ods(b"<table name='x'><table-row number-rows-repeated='9000000000'><table-cell value='7'/></table-row></table>").unwrap_err(),TALL);
        assert_eq!(parse_ods(b"<table name='x'><table-row><table-cell><p><s c='999999999'/></p></table-cell></table-row></table>").unwrap_err(),FIELD);
        assert_eq!(
            parse_xlsx(
                b"<sheetData><row><c r='AG1'><v>1</v></c></row></sheetData>",
                |_| unreachable!()
            )
            .unwrap_err(),
            WIDE
        );
    }
}
