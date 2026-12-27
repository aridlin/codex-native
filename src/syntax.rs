// Lightweight highlighting for short snippets. Offsets in GtkTextBuffer are
// Unicode characters. Text stays exactly as entered for copy, undo and save.
use gtk::prelude::*;
const LIMIT: i32 = 32_768;
const COLORS: [&str; 5] = ["#86ee76", "#ffd186", "#8ad7d0", "#93af96", "#cdf99b"];
fn language(lang: &str) -> &str {
    lang.rsplit('.').next().unwrap_or(lang)
}
fn hash_comments(lang: &str) -> Option<bool> {
    match language(lang) {
        "python" | "py" | "sh" | "shell" | "bash" | "zsh" | "ruby" | "rb" | "toml" | "yaml"
        | "yml" => Some(true),
        "rust" | "rs" | "c" | "h" | "cpp" | "c++" | "cs" | "c#" | "js" | "javascript" | "ts"
        | "typescript" | "jsx" | "tsx" | "json" | "java" | "go" | "swift" | "kotlin" | "kt"
        | "css" => Some(false),
        _ => None,
    }
}
fn tokens(text: &str, hash: bool) -> Vec<(usize, usize, usize)> {
    let c: Vec<_> = text.chars().collect();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < c.len() && spans.len() < 3000 {
        let start = i;
        let ch = c[i];
        i += 1;
        let kind = if (hash && ch == '#') || (!hash && ch == '/' && c.get(i) == Some(&'/')) {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            3
        } else if !hash && ch == '/' && c.get(i) == Some(&'*') {
            i += 1;
            while i < c.len() {
                i += 1;
                if c[i - 1] == '*' && c.get(i) == Some(&'/') {
                    i += 1;
                    break;
                }
            }
            3
        } else if matches!(ch, '"' | '\'' | '`') {
            while i < c.len() {
                let next = c[i];
                i += 1;
                if next == '\\' && i < c.len() {
                    i += 1;
                } else if next == ch || next == '\n' {
                    break;
                }
            }
            1
        } else if ch.is_ascii_digit() {
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_' || c[i] == '.') {
                i += 1;
            }
            1
        } else if ch.is_alphabetic() || ch == '_' {
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            match word.as_str() {
                "as" | "let" | "pub" | "const" | "mut" | "enum" | "fn" | "struct" | "impl"
                | "trait" | "mod" | "use" | "match" | "move" | "async" | "await" | "if"
                | "else" | "elif" | "var" | "function" | "class" | "def" | "type" | "in"
                | "for" | "while" | "loop" | "do" | "continue" | "break" | "return" | "yield"
                | "import" | "from" | "export" | "default" | "switch" | "case" | "true"
                | "false" | "null" | "True" | "False" | "None" | "try" | "catch" | "except"
                | "with" | "new" | "static" | "public" | "private" | "void" | "func"
                | "package" => 0,
                "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize"
                | "f32" | "f64" | "int" | "str" | "string" | "bool" | "number" | "char"
                | "float" | "double" => 2,
                _ if c.get(i) == Some(&'(') => 4,
                _ if ch.is_uppercase() => 2,
                _ => continue,
            }
        } else {
            continue;
        };
        spans.push((kind, start, i));
    }
    spans
}
pub fn apply(buffer: &gtk::TextBuffer, lang: &str) {
    if buffer.char_count() > LIMIT {
        return;
    }
    let Some(hash) = hash_comments(&lang.to_ascii_lowercase()) else {
        return;
    };
    let (a, b) = buffer.bounds();
    let tags: Vec<_> = COLORS
        .iter()
        .enumerate()
        .map(|(i, color)| {
            let name = format!("press-code-{i}");
            let tag = buffer.tag_table().lookup(&name).unwrap_or_else(|| {
                let tag = gtk::TextTag::builder()
                    .name(&name)
                    .foreground(*color)
                    .build();
                buffer.tag_table().add(&tag);
                tag
            });
            buffer.remove_tag(&tag, &a, &b);
            tag
        })
        .collect();
    for (k, start, end) in tokens(&buffer.text(&a, &b, false), hash) {
        buffer.apply_tag(
            &tags[k],
            &buffer.iter_at_offset(start as i32),
            &buffer.iter_at_offset(end as i32),
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_chars_and_strings_keep_offsets() {
        let text = "λ = \"#\" # note";
        assert_eq!(tokens(text, true), [(1, 4, 7), (3, 8, 14)]);
        assert_eq!(
            tokens("fn run(x: f64)", false),
            [(0, 0, 2), (4, 3, 6), (2, 10, 13)]
        );
        assert_eq!(hash_comments("canvas.rs"), Some(false));
        assert_eq!(hash_comments("plain.txt"), None);
    }
}
