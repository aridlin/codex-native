//! A read-only view over extracted text. No external resources or arbitrary
//! font, colour, markup or other file-supplied GTK styling are accepted.
use super::{
    State, press,
    sheet::workbook::xml::{self, Attributes, Event},
    ui,
};
use gtk::{pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

pub(super) struct Document {
    pub text: String,
    pub rich: Rich,
}

pub(super) struct Viewer {
    pub button: gtk::Button,
    label: gtk::Label,
    doc: RefCell<Option<Document>>,
    formatted: Cell<bool>,
}

impl Viewer {
    pub fn new(line: &gtk::Box) -> Self {
        let button = gtk::Button::new();
        button.add_css_class("markdown-mode");
        button.set_visible(false);
        let label = ui::label("", "action");
        press::key(&button, &label, press::Style::Key);
        line.append(&button);
        Self {
            button,
            label,
            doc: RefCell::default(),
            formatted: Cell::new(false),
        }
    }
    pub fn clear(&self) {
        self.button.set_visible(false);
        self.doc.take();
    }
}

impl State {
    pub(super) fn copy_text(&self) -> String {
        self.office
            .doc
            .borrow()
            .as_ref()
            .map(|d| d.text.clone())
            .unwrap_or_else(|| ui::content(&self.editor))
    }
    pub(super) fn install_document(&self, doc: Document, scoped: bool, line: usize) {
        self.office.doc.replace(Some(doc));
        self.office.button.set_visible(true);
        self.copy.set_visible(true);
        self.copy.set_tooltip_text(Some("Copy extracted text"));
        self.edit.set_visible(!scoped);
        self.show_document(line == 0);
        if line != 0 && !self.search.jump(line) {
            self.status(&format!("Line {line} unavailable · Document text"));
        }
    }
    pub(super) fn switch_document(&self) {
        if self.office.button.is_mapped() {
            self.search.close();
            self.show_document(!self.office.formatted.get());
            self.editor.grab_focus();
        }
    }
    fn show_document(&self, formatted: bool) {
        let view = &self.office;
        let doc = view.doc.borrow();
        let Some(doc) = doc.as_ref() else {
            return;
        };
        view.formatted.set(formatted);
        let (caption, hint) = if formatted {
            self.set_text(&doc.rich.text);
            doc.rich.apply(&self.editor.buffer());
            self.search.raise();
            self.status("Document · simplified layout");
            ("PLAIN TEXT", "Show extracted text · Ctrl M")
        } else {
            self.set_text(&doc.text);
            self.status("Document text");
            ("FORMATTED", "Show formatted text · Ctrl M")
        };
        view.label.set_text(caption);
        view.button.set_tooltip_text(Some(hint));
        view.button
            .update_property(&[gtk::accessible::Property::Label(hint)]);
    }
}

#[derive(Default)]
pub(super) struct Rich {
    text: String,
    offset: i32,
    spans: Vec<(Face, i32, i32)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    Body,
    Title,
    Heading,
    Subheading,
    Bold,
    Italic,
    Underline,
    Strike,
    List,
    Header,
    Row,
    Odd,
}

impl Face {
    fn tag(self, buffer: &gtk::TextBuffer) -> gtk::TextTag {
        let name = format!("office-{self:?}");
        if let Some(tag) = buffer.tag_table().lookup(&name) {
            return tag;
        }
        let builder = gtk::TextTag::builder().name(&name);
        let tag = match self {
            Self::Body => builder
                .pixels_above_lines(2)
                .pixels_below_lines(6)
                .pixels_inside_wrap(2),
            Self::Title => builder
                .family("Archivo Black")
                .weight(900)
                .scale(1.48)
                .foreground("#86ee76")
                .pixels_above_lines(6)
                .pixels_below_lines(10),
            Self::Heading => builder
                .weight(700)
                .scale(1.3)
                .foreground("#86ee76")
                .pixels_above_lines(10)
                .pixels_below_lines(6),
            Self::Subheading => builder
                .weight(700)
                .scale(1.1)
                .foreground("#abcbab")
                .pixels_above_lines(8)
                .pixels_below_lines(4),
            Self::Bold => builder.weight(700),
            Self::Italic => builder.style(pango::Style::Italic),
            Self::Underline => builder.underline(pango::Underline::Single),
            Self::Strike => builder.strikethrough(true),
            Self::List => builder.left_margin(18).indent(-17).pixels_below_lines(4),
            Self::Header => builder
                .weight(700)
                .foreground("#86ee76")
                .paragraph_background("#155835")
                .pixels_above_lines(5)
                .pixels_below_lines(5),
            Self::Row | Self::Odd => builder
                .paragraph_background(if self == Self::Row {
                    "#092c1a"
                } else {
                    "#103922"
                })
                .pixels_above_lines(4)
                .pixels_below_lines(4),
        }
        .build();
        buffer.tag_table().add(&tag);
        tag
    }
}
impl Rich {
    fn apply(&self, buffer: &gtk::TextBuffer) {
        for &(face, start, end) in &self.spans {
            buffer.apply_tag(
                &face.tag(buffer),
                &buffer.iter_at_offset(start),
                &buffer.iter_at_offset(end),
            );
        }
    }
}

const LARGE: &str = "Use plain document text.";
type Result<T> = std::result::Result<T, &'static str>;

// Bound both the GTK work and the formatted expansion. Larger documents
// continue to use the ordinary text extractor and its search and copy tools.
const MAX_TEXT: usize = 128 * 1024;
const MAX_SPANS: usize = 4096;

impl Rich {
    fn push(&mut self, text: &str) -> Result<()> {
        if self.text.len() + text.len() > MAX_TEXT {
            return Err(LARGE);
        }
        self.text.push_str(text);
        self.offset += text.chars().count() as i32;
        Ok(())
    }
    fn mark(&mut self, face: Face, start: i32) -> Result<()> {
        if self.spans.len() >= MAX_SPANS {
            return Err(LARGE);
        }
        if start < self.offset {
            self.spans.push((face, start, self.offset));
        }
        Ok(())
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Style {
    face: Option<Face>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}
impl Style {
    fn named(name: &str) -> Self {
        let name = name
            .to_ascii_lowercase()
            .replace("_20_", "")
            .replace([' ', '-'], "");
        let mut s = Self::default();
        if name == "title" {
            s.face = Some(Face::Title)
        } else if name.starts_with("heading") || name == "subtitle" {
            s.face = Some(if matches!(name.as_str(), "heading" | "heading1") {
                Face::Heading
            } else {
                Face::Subheading
            });
        } else if name.starts_with("listbullet") || name.starts_with("listnumber") {
            s.face = Some(Face::List)
        } else if matches!(name.as_str(), "strong" | "strongemphasis" | "bold") {
            s.bold = true
        } else if matches!(name.as_str(), "emphasis" | "italic") {
            s.italic = true
        }
        s
    }
    fn odt(&mut self, a: &Attributes<'_>) {
        self.bold |= a
            .get("font-weight")
            .is_some_and(|s| matches!(s.as_str(), "bold" | "700" | "800" | "900"));
        self.italic |= a
            .get("font-style")
            .is_some_and(|s| matches!(s.as_str(), "italic" | "oblique"));
        self.underline |= a.get("text-underline-style").is_some_and(|s| s != "none");
        self.strike |= a
            .get("text-line-through-style")
            .is_some_and(|s| s != "none");
    }
    fn merge(&mut self, other: Self) {
        self.face = other.face.or(self.face);
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.strike |= other.strike;
    }
}

#[derive(Default)]
struct Paragraph {
    chunks: Vec<(Style, String)>,
    style: Style,
}
impl Paragraph {
    fn push(&mut self, mut style: Style, text: &str) {
        if text.is_empty() {
            return;
        }
        style.merge(self.style);
        if let Some((last, s)) = self.chunks.last_mut()
            && *last == style
        {
            s.push_str(text);
        } else {
            self.chunks.push((style, text.to_owned()));
        }
    }
    fn width(&self) -> usize {
        self.chunks.iter().map(|(_, s)| s.chars().count()).sum()
    }
    fn render(&self, out: &mut Rich, cell: bool) -> Result<()> {
        let start = out.offset;
        if !cell && self.style.face == Some(Face::List) {
            out.push("• ")?;
        }
        for (style, text) in &self.chunks {
            let from = out.offset;
            out.push(text)?;
            if style.bold {
                out.mark(Face::Bold, from)?;
            }
            if style.italic {
                out.mark(Face::Italic, from)?;
            }
            if style.underline {
                out.mark(Face::Underline, from)?;
            }
            if style.strike {
                out.mark(Face::Strike, from)?;
            }
        }
        if !cell {
            out.mark(self.style.face.unwrap_or(Face::Body), start)?;
            out.push("\n")?;
        }
        Ok(())
    }
}

// Padding is capped for wide tables so the native text view can wrap long
// fields in a narrow pane without extending the width of the window.
fn table(rows: &[Vec<Paragraph>], out: &mut Rich) -> Result<()> {
    let mut widths = [0; 32];
    for row in rows {
        for (i, p) in row.iter().enumerate() {
            if i >= widths.len() {
                return Err(LARGE);
            }
            widths[i] = widths[i].max(p.width().min(24));
        }
    }
    for (n, row) in rows.iter().enumerate() {
        let start = out.offset;
        out.push(" ")?;
        for (i, p) in row.iter().enumerate() {
            p.render(out, true)?;
            if i + 1 < row.len() {
                out.push(&" ".repeat(widths[i].saturating_sub(p.width())))?;
                out.push(" │ ")?;
            }
        }
        out.mark(
            match n {
                0 => Face::Header,
                n if n % 2 == 1 => Face::Row,
                _ => Face::Odd,
            },
            start,
        )?;
        out.push("\n")?;
    }
    out.push("\n")
}

#[derive(Default)]
struct Reader {
    styles: HashMap<String, Style>,
    definition: Option<(String, Style)>,
    inline: Style,
    nesting: Vec<Style>,
    paragraph: Option<Paragraph>,
    list_depth: usize,
    word_text: bool,
    rows: Option<Vec<Vec<Paragraph>>>,
    cell: Option<Paragraph>,
    parts: usize,
    bytes: usize,
    out: Rich,
}
impl Reader {
    fn style(&self, key: Option<String>) -> Style {
        let Some(key) = key else {
            return Style::default();
        };
        self.styles
            .get(&key)
            .copied()
            .unwrap_or_else(|| Style::named(&key))
    }
    fn text(&mut self, text: &str) -> Result<()> {
        self.bytes += text.len();
        if self.bytes > MAX_TEXT {
            return Err(LARGE);
        }
        if let Some(p) = &mut self.paragraph {
            p.push(self.inline, text);
        }
        Ok(())
    }
    fn start(&mut self, name: &str, a: Attributes<'_>, word: bool) -> Result<()> {
        self.parts += 1;
        if self.parts > 50_000 {
            return Err(LARGE);
        }
        match name {
            "style" if !word => {
                if let Some(key) = a.get("name") {
                    let mut style = Style::named(&key);
                    style.merge(self.style(a.get("parent-style-name")));
                    self.definition = Some((key, style));
                }
            }
            "text-properties" if !word => {
                if let Some((_, s)) = &mut self.definition {
                    s.odt(&a);
                }
            }
            "p" | "h" => {
                if self.paragraph.is_some() {
                    return Err(LARGE);
                }
                let mut style = self.style(a.get("style-name"));
                if name == "h" {
                    style.face = Some(
                        if a.get("outline-level").as_deref().is_none_or(|s| s == "1") {
                            Face::Heading
                        } else {
                            Face::Subheading
                        },
                    );
                } else if self.list_depth > 0 {
                    style.face = Some(Face::List);
                }
                self.paragraph = Some(Paragraph {
                    style,
                    ..Default::default()
                });
            }
            "pStyle" if word => {
                let s = self.style(a.get("val"));
                if let Some(p) = &mut self.paragraph {
                    p.style.merge(s);
                }
            }
            "outlineLvl" if word => {
                if let Some(p) = &mut self.paragraph {
                    p.style.face = Some(if a.get("val").as_deref() == Some("0") {
                        Face::Heading
                    } else {
                        Face::Subheading
                    });
                }
            }
            "list-item" if !word => self.list_depth += 1,
            "numPr" if word => {
                if let Some(p) = &mut self.paragraph {
                    p.style.face = Some(Face::List);
                }
            }
            "span" | "r" => {
                self.nesting.push(self.inline);
                self.inline.merge(self.style(a.get("style-name")));
            }
            "rStyle" if word => self.inline.merge(self.style(a.get("val"))),
            "b" | "i" | "u" | "strike" | "dstrike" if word && !self.nesting.is_empty() => {
                let on = !a
                    .get("val")
                    .is_some_and(|v| matches!(v.as_str(), "false" | "none" | "off" | "0"));
                match name {
                    "b" => self.inline.bold = on,
                    "i" => self.inline.italic = on,
                    "u" => self.inline.underline = on,
                    _ => self.inline.strike = on,
                }
            }
            "t" if word => self.word_text = true,
            "tab" if !word || !self.nesting.is_empty() => self.text("\t")?,
            "br" | "line-break" | "cr" => self.text("\n")?,
            "s" if !word => {
                let count = a
                    .get("c")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1);
                if count > 256 {
                    return Err(LARGE);
                }
                self.text(&" ".repeat(count))?;
            }
            "tbl" | "table" => {
                if self.rows.is_some() {
                    return Err(LARGE);
                }
                self.rows = Some(vec![]);
            }
            "tr" | "table-row" => {
                self.rows.as_mut().ok_or(LARGE)?.push(vec![]);
            }
            "tc" | "table-cell" | "covered-table-cell" => {
                if self.cell.is_some() || a.get("number-columns-repeated").is_some_and(|n| n != "1")
                {
                    return Err(LARGE);
                }
                self.cell = Some(Paragraph::default());
            }
            _ => {}
        }
        Ok(())
    }
    fn end(&mut self, name: &str) -> Result<()> {
        match name {
            "style" => {
                if let Some((key, value)) = self.definition.take() {
                    self.styles.insert(key, value);
                }
            }
            "list-item" => self.list_depth = self.list_depth.saturating_sub(1),
            "span" | "r" => self.inline = self.nesting.pop().ok_or(LARGE)?,
            "t" => self.word_text = false,
            "p" | "h" => {
                let mut p = self.paragraph.take().ok_or(LARGE)?;
                if let Some(cell) = &mut self.cell {
                    if !cell.chunks.is_empty() {
                        cell.push(Style::default(), " ");
                    }
                    cell.chunks.append(&mut p.chunks);
                } else {
                    p.render(&mut self.out, false)?;
                }
            }
            "tc" | "table-cell" | "covered-table-cell" => {
                let row = self.rows.as_mut().and_then(|r| r.last_mut()).ok_or(LARGE)?;
                row.push(self.cell.take().ok_or(LARGE)?);
            }
            "tbl" | "table" => table(&self.rows.take().ok_or(LARGE)?, &mut self.out)?,
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn parse(bytes: &[u8], ext: &str) -> Option<Rich> {
    if !matches!(ext, "docx" | "odt" | "ott") {
        return None;
    }
    let word = ext == "docx";
    let mut r = Reader::default();
    xml::read(bytes, |event| {
        match event {
            Event::Start(name, attrs) => r.start(name, attrs, word)?,
            Event::End(name) => r.end(name)?,
            Event::Text(text) if r.paragraph.is_some() && (!word || r.word_text) => {
                let mut s = String::new();
                super::entities(text, &mut s);
                r.text(&s)?;
            }
            _ => {}
        }
        Ok(())
    })
    .ok()?;
    (!r.out.text.trim().is_empty() && r.out.text.lines().all(|l| l.len() <= 8192)).then_some(r.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(doc: &Rich, style: Face) -> Vec<String> {
        doc.spans
            .iter()
            .filter(|(face, _, _)| *face == style)
            .map(|&(_, a, b)| {
                doc.text
                    .chars()
                    .skip(a as usize)
                    .take((b - a) as usize)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn word_runs_use_character_offsets_and_do_not_leak_emphasis() {
        let xml = r#"<w:document>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
        <w:r><w:t>Łódź &amp; </w:t></w:r>
        <w:r><w:rPr><w:b/><w:i w:val="0"/><w:u w:val="single"/></w:rPr><w:t>Żory</w:t></w:r>
        <w:r><w:t>!</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr/></w:pPr><w:r><w:rPr><w:strike/></w:rPr><w:t>One</w:t></w:r></w:p></w:document>"#;
        let doc = parse(xml.as_bytes(), "docx").unwrap();
        assert_eq!(doc.text, "Łódź & Żory!\n• One\n");
        assert_eq!(styled(&doc, Face::Heading), ["Łódź & Żory!"]);
        assert_eq!(styled(&doc, Face::Bold), ["Żory"]);
        assert_eq!(styled(&doc, Face::Underline), ["Żory"]);
        assert_eq!(styled(&doc, Face::Strike), ["One"]);
        assert!(styled(&doc, Face::Italic).is_empty());
    }
    #[test]
    fn odt_style_names_nested_runs_and_lists() {
        let xml=br#"<root>
        <style:style style:name="T1"><style:text-properties fo:font-style="italic"/></style:style>
        <text:h text:outline-level="2">Section</text:h>
        <text:list><text:list-item><text:p>One<text:s text:c="2"/><text:span text:style-name="T1">two<text:span text:style-name="Strong_20_Emphasis">!</text:span></text:span>.</text:p></text:list-item></text:list>
        </root>"#;
        let doc = parse(xml, "odt").unwrap();
        assert_eq!(doc.text, "Section\n• One  two!.\n");
        assert_eq!(styled(&doc, Face::Subheading), ["Section"]);
        assert_eq!(styled(&doc, Face::Bold), ["!"]);
        assert_eq!(styled(&doc, Face::Italic), ["two", "!"]);
    }
    #[test]
    fn table_empty_cells_and_multi_paragraph_values_keep_columns() {
        let xml=br#"<w:tbl><w:tr>
        <w:tc><w:p><w:r><w:t>Site</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Note</w:t></w:r></w:p></w:tc>
        </w:tr><w:tr><w:tc><w:p/></w:tc><w:tc><w:p><w:r><w:t>Good</w:t></w:r></w:p>
        <w:p><w:r><w:t>view</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let doc = parse(xml, "docx").unwrap();
        assert_eq!(styled(&doc, Face::Header), [" Site │ Note"]);
        assert_eq!(styled(&doc, Face::Row), ["      │ Good view"]);
    }
    #[test]
    fn use_existing_text_fallback_for_oversized_or_unsupported_documents() {
        for xml in [
            "<p>small".to_string(),
            "<p>foo<s c='9999999999'/></p>".into(),
            "<!DOCTYPE p><p>abc</p>".into(),
            format!("<root>{}</root>", "<p>Hello</p>".repeat(MAX_SPANS + 1)),
            format!("<root>{}</root>", "<p>abcdefghijklmno</p>".repeat(10000)),
            format!("<p>{}</p>", "a".repeat(8193)),
            "<table><table>nested</table></table>".into(),
        ] {
            assert!(parse(xml.as_bytes(), "odt").is_none());
        }
        assert!(parse(b"<p>sample</p>", "odp").is_none());
    }
}
