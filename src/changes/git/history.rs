//! Local history. Resolve HEAD once, then use full object IDs for every diff.
//! No request uses a displayed title, a pathspec or an index entry.
use super::{Result, Snapshot, git, index::oid, label, patch, repository};
use std::path::Path;

const BAD: &str = "Could not read the commit list. Refresh to try again.";

#[derive(Clone, Debug)]
pub(crate) struct Commit {
    pub id: String,
    pub date: String,
    pub author: String,
    pub subject: String,
    parents: Vec<String>,
}

impl Commit {
    pub fn detail(&self) -> String {
        let kind = match self.parents.len() {
            0 => "  ·  History start",
            1 => "",
            _ => "  ·  Merge vs first parent",
        };
        format!("{}  ·  {}{kind}", self.date, self.author)
    }
    pub fn matches(&self, query: &str) -> bool {
        let text =
            format!("{} {} {} {}", self.id, self.date, self.author, self.subject).to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    }
    pub fn patch(&self, root: &Path) -> Result<Option<(String, patch::Review)>> {
        if repository(root)? != root {
            return Err(super::STALE);
        }
        let mut args = vec![
            "--no-replace-objects",
            "diff-tree",
            "-r",
            "-p",
            "--no-commit-id",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--find-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-O/dev/null",
        ];
        if let Some(first) = self.parents.first() {
            args.push(first);
        } else {
            // A shallow boundary also has no parents in git log. Do not
            // present the entire tree as newly added in a shallow clone.
            let raw = git(
                root,
                &["--no-replace-objects", "cat-file", "commit", &self.id],
                &[],
            )?;
            if raw
                .split(|b| *b == b'\n')
                .take_while(|line| !line.is_empty())
                .any(|line| line.starts_with(b"parent "))
            {
                return Err("Parent commit unavailable in this shallow repository.");
            }
            args.push("--root");
        }
        args.extend([self.id.as_str(), "--"]);
        let bytes = git(root, &args, &[])?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let text = String::from_utf8(bytes).map_err(|_| "This diff contains non-UTF-8 text.")?;
        let review = patch::Review::parse(text.clone())?;
        Ok(Some((text, review)))
    }
}

fn display(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let mut name = label(Path::new(text.as_ref()));
    if let Some((pos, _)) = name.char_indices().nth(1024) {
        name.truncate(pos);
        name.push('…');
    }
    name
}

fn parse(data: &[u8]) -> Result<Vec<Commit>> {
    let mut fields = data.strip_suffix(b"\0").ok_or(BAD)?.split(|b| *b == 0);
    let mut commits = Vec::new();
    while let Some(bytes) = fields.next() {
        let id = std::str::from_utf8(bytes).map_err(|_| BAD)?;
        let parents = std::str::from_utf8(fields.next().ok_or(BAD)?).map_err(|_| BAD)?;
        if !oid(id)
            || parents
                .split_ascii_whitespace()
                .any(|parent| !oid(parent) || parent.len() != id.len())
        {
            return Err(BAD);
        }
        let date = display(fields.next().ok_or(BAD)?);
        let author = display(fields.next().ok_or(BAD)?);
        let subject = display(fields.next().ok_or(BAD)?);
        commits.push(Commit {
            id: id.to_string(),
            parents: parents
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect(),
            date,
            author,
            subject: if subject.is_empty() {
                "(No subject)".into()
            } else {
                subject
            },
        });
    }
    Ok(commits)
}

pub(crate) fn recent(snapshot: &Snapshot) -> Result<Vec<Commit>> {
    if snapshot.head == "(initial)" {
        return Ok(Vec::new());
    }
    if !oid(&snapshot.head) {
        return Err(BAD);
    }
    let data = git(
        &snapshot.root,
        &[
            "--no-replace-objects",
            "-c",
            "log.showSignature=false",
            "log",
            "-z",
            "--no-decorate",
            "--no-notes",
            "--no-use-mailmap",
            "--max-count=200",
            "--encoding=UTF-8",
            "--format=%H%x00%P%x00%as%x00%an%x00%s",
            &snapshot.head,
            "--",
        ],
        &[],
    )?;
    let rows = parse(&data)?;
    if rows.first().is_none_or(|r| r.id != snapshot.head) {
        return Err(BAD);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_uses_validated_objects_and_escaped_labels() {
        let id = "a".repeat(40);
        let msg = format!("{id}\0\x002026-01-03\0Al\tLee\0Łódź orchard\0");
        let list = parse(msg.as_bytes()).unwrap();
        assert!(list[0].matches("orchard al łódź aaaaaa 2026"));
        assert!(!list[0].author.contains('\t'));
        assert!(parse(msg.trim_end_matches('\0').as_bytes()).is_err());
        assert!(parse(msg.replace("\0\0", "\0--bad\0").as_bytes()).is_err());
        assert!(parse(msg.replace(&id, "--bad").as_bytes()).is_err());
    }
}
