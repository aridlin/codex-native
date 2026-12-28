//! Small worktree snapshots. Preserve raw Git paths through lookup.
//! Only labels are escaped for presentation. Never parse a filename from a diff.
pub(super) mod commit;
pub(super) mod history;
pub(super) mod index;
pub(crate) mod worktrees;
use crate::{explorer, patch};
use std::{
    ffi::{OsStr, OsString},
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::PermissionsExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, &'static str>;
const MAX_ROWS: usize = 10_000;
const FAILURE: &str = "Could not read Git changes. Check the folder and refresh.";
const TOO_BIG: &str = "Git output exceeds 2 MiB. Narrow the changes and refresh.";
const STALE: &str = "The change is no longer available. Refresh the list.";
const NO_REPO: &str = "Open a folder in a Git working tree to see changes.";
const OVERFLOW: &str = "More than 10,000 entries. Narrow the changes and refresh.";

fn git(root: &Path, args: &[&str], paths: &[&Path]) -> Result<Vec<u8>> {
    run(root, args, paths, Stdio::null())
}
fn run(root: &Path, args: &[&str], paths: &[&Path], input: Stdio) -> Result<Vec<u8>> {
    let timeout = if args.windows(2).any(|p| p == ["worktree", "add"]) {
        "45"
    } else {
        "5"
    };
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.args([
        "-k",
        "1",
        timeout,
        "/usr/bin/git",
        "--no-pager",
        "--no-optional-locks",
        "--literal-pathspecs",
    ])
    .env_clear()
    .env("PATH", "/usr/bin:/bin")
    .env("LC_ALL", "C.UTF-8")
    .env("GIT_CONFIG_NOSYSTEM", "1")
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_NO_LAZY_FETCH", "1")
    .env("GIT_ALLOW_PROTOCOL", "")
    .current_dir(root)
    .stdin(input)
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    for setting in [
        "core.hooksPath=/dev/null",
        "core.fsmonitor=false",
        "maintenance.auto=false",
        "gc.auto=0",
        "diff.autoRefreshIndex=false",
        "color.ui=false",
        "diff.relative=false",
        "diff.submodule=short",
        "core.quotePath=true",
        "core.untrackedCache=false",
    ] {
        cmd.arg("-c").arg(setting);
    }
    let mut child = cmd
        .args(args)
        .args(paths)
        .spawn()
        .map_err(|_| "Install Git and coreutils to inspect changes.")?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .ok_or(FAILURE)?
        .take(patch::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    let status = child.wait().map_err(|_| FAILURE)?;
    if bytes.len() > patch::MAX_BYTES {
        return Err(TOO_BIG);
    }
    if status.code() == Some(124) {
        return Err("Git took too long. Refresh to try again.");
    }
    if !status.success() || result.is_err() {
        return Err(FAILURE);
    }
    Ok(bytes)
}

fn repository(folder: &Path) -> Result<PathBuf> {
    // Status can invoke clean/process filters even when diff helpers are disabled.
    // Read names only, honoring active local includes, before touching the index.
    let keys = git(
        folder,
        &["config", "--includes", "--name-only", "--null", "--list"],
        &[],
    )?;
    if keys
        .split(|b| *b == 0)
        .any(|k| k.starts_with(b"filter.") && (k.ends_with(b".clean") || k.ends_with(b".process")))
    {
        return Err("Worktree preview is unavailable with local Git clean filters.");
    }
    let mut top = git(folder, &["rev-parse", "--show-toplevel"], &[]).map_err(|_| NO_REPO)?;
    if top.pop() != Some(b'\n') {
        return Err(NO_REPO);
    }
    let root = PathBuf::from(OsString::from_vec(top));
    if !root.is_absolute() || !folder.starts_with(&root) {
        return Err(NO_REPO);
    }
    Ok(root)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Group {
    Conflict,
    Worktree,
    Staged,
    Untracked,
}
impl Group {
    pub fn name(self) -> &'static str {
        match self {
            Self::Worktree => "Unstaged",
            Self::Staged => "Staged",
            Self::Untracked => "Untracked",
            Self::Conflict => "Conflict",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub group: Group,
    pub status: char,
    pub path: PathBuf,
    pub old: Option<PathBuf>,
    // Include both object IDs and modes in equality. A row can stay "MM"
    // across unrelated versions of either the staged or committed file.
    record: Option<Record>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Record {
    xy: [u8; 2],
    head_mode: String,
    staged_mode: String,
    work_mode: String,
    head_object: String,
    staged_object: String,
}
impl Entry {
    pub fn title(&self) -> String {
        let path = label(&self.path);
        if let Some(old) = &self.old {
            format!("{} → {path}", label(old))
        } else {
            path
        }
    }
}
pub(super) struct Snapshot {
    pub root: PathBuf,
    pub branch: String,
    pub entries: Vec<Entry>,
    pub head: String,
}

pub(super) fn label(path: &Path) -> String {
    use std::fmt::Write;
    let Some(text) = path.to_str() else {
        // Non-UTF-8 names must still be distinguishable in the list.
        let s = quote("", path);
        return s[2..s.len() - 1].to_owned();
    };
    let mut name = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => name.push_str("\\\\"),
            '\n' => name.push_str("\\n"),
            '\r' => name.push_str("\\r"),
            '\t' => name.push_str("\\t"),
            c if c.is_control()
                || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}') =>
            {
                let _ = write!(name, "\\u{{{:x}}}", c as u32);
            }
            c => name.push(c),
        }
    }
    name
}
fn path(raw: &[u8]) -> Result<PathBuf> {
    let p = Path::new(OsStr::from_bytes(raw));
    if raw.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(FAILURE);
    }
    Ok(p.to_owned())
}
fn parse(root: PathBuf, bytes: &[u8]) -> Result<Snapshot> {
    let mut branch = String::new();
    let mut head = String::new();
    let mut entries = Vec::new();
    let mut records = bytes.split(|&v| v == 0);
    while let Some(record) = records.next() {
        if let Some(oid) = record.strip_prefix(b"# branch.oid ") {
            head = String::from_utf8_lossy(oid).into_owned();
            continue;
        }
        if let Some(name) = record.strip_prefix(b"# branch.head ") {
            branch = label(Path::new(OsStr::from_bytes(name)));
            continue;
        }
        let Some(&kind) = record.first() else {
            continue;
        };
        if matches!(kind, b'#' | b'!') {
            continue;
        }
        let (group, n) = match kind {
            b'1' => (None, 9),
            b'2' => (None, 10),
            b'u' => (Some(Group::Conflict), 11),
            b'?' => (Some(Group::Untracked), 2),
            _ => return Err(FAILURE),
        };
        let fields = record.splitn(n, |&v| v == b' ').collect::<Vec<_>>();
        if fields.len() != n {
            return Err(FAILURE);
        }
        let filename = path(fields[n - 1])?;
        if let Some(group) = group {
            // A nested repository is reported as an untracked folder, not a file.
            if fields[n - 1].ends_with(b"/") {
                continue;
            }
            let status = if group == Group::Conflict { 'U' } else { '?' };
            entries.push(Entry {
                group,
                status,
                path: filename,
                old: None,
                record: None,
            });
        } else {
            let original = if kind == b'2' {
                Some(path(records.next().ok_or(FAILURE)?)?)
            } else {
                None
            };
            let [x, y] = fields[1] else {
                return Err(FAILURE);
            };
            let field = |i: usize| String::from_utf8_lossy(fields[i]).into_owned();
            let state = Record {
                xy: [*x, *y],
                head_mode: field(3),
                staged_mode: field(4),
                work_mode: field(5),
                head_object: field(6),
                staged_object: field(7),
            };
            for (group, status) in [(Group::Staged, *x as char), (Group::Worktree, *y as char)] {
                if status == '.' {
                    continue;
                }
                let old = if matches!(status, 'R' | 'C') {
                    original.clone()
                } else {
                    None
                };
                entries.push(Entry {
                    group,
                    status,
                    path: filename.clone(),
                    old,
                    record: Some(state.clone()),
                });
            }
        }
        if entries.len() > MAX_ROWS {
            return Err(OVERFLOW);
        }
    }
    entries.sort_by_key(|e| e.group);
    Ok(Snapshot {
        root,
        branch,
        head,
        entries,
    })
}
pub(super) fn scan(folder: &Path) -> Result<Snapshot> {
    let root = repository(folder)?;
    let bytes = git(
        &root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--renames",
        ],
        &[],
    )?;
    parse(root, &bytes)
}

// Read exactly one new file through a pinned regular-file descriptor. Do not
// let git diff --no-index recurse into a directory or try to read a FIFO.
fn quote(side: &str, path: &Path) -> String {
    use std::fmt::Write;
    let mut s = format!("\"{side}/");
    for &b in path.as_os_str().as_bytes() {
        match b {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            32..=126 => s.push(b as char),
            _ => {
                let _ = write!(s, "\\{b:03o}");
            }
        }
    }
    s.push('"');
    s
}
fn untracked(root: &Path, path: &Path) -> Result<String> {
    let (_, file) = explorer::Selection::for_path(&root.join(path))
        .and_then(|s| s.open())
        .map_err(
            |_| "Only regular untracked files can be previewed. Refresh if the file changed.",
        )?;
    let mode = if file.metadata().map_err(|_| STALE)?.permissions().mode() & 0o100 != 0 {
        "100755"
    } else {
        "100644"
    };
    let mut bytes = Vec::new();
    file.take(patch::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| STALE)?;
    if bytes.len() > patch::MAX_BYTES {
        return Err(TOO_BIG);
    }
    let a = quote("a", path);
    let b = quote("b", path);
    let mut text = format!("diff --git {a} {b}\nnew file mode {mode}\n");
    if bytes.is_empty() {
        return Ok(text);
    }
    if bytes.contains(&0) {
        return Ok(format!("{text}Binary files /dev/null and {b} differ\n"));
    }
    let body = std::str::from_utf8(&bytes).map_err(|_| "This file is not UTF-8 text.")?;
    let n = body.split_inclusive('\n').count();
    if n > 49_990 {
        return Err("This file exceeds the patch line limit.");
    }
    text.push_str(&format!("--- /dev/null\n+++ {b}\n@@ -0,0 +1,{n} @@\n"));
    for line in body.split_inclusive('\n') {
        text.push('+');
        text.push_str(line);
    }
    if !body.ends_with('\n') {
        text.push_str("\n\\ No newline at end of file\n");
    }
    Ok(text)
}
pub(super) fn diff(root: &Path, file: &Entry) -> Result<(String, patch::Review)> {
    if repository(root)? != root {
        return Err(STALE);
    }
    let text = if file.group == Group::Untracked {
        let check = git(
            root,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=all",
                "--",
            ],
            &[&file.path],
        )?;
        if check.strip_prefix(b"? ").and_then(|s| s.strip_suffix(&[0]))
            != Some(file.path.as_os_str().as_bytes())
        {
            return Err(STALE);
        }
        untracked(root, &file.path)?
    } else {
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--find-renames",
            "-O/dev/null",
        ];
        if file.group == Group::Staged {
            args.push("--cached");
        }
        if file.group == Group::Conflict {
            args.push("--ours");
        }
        args.push("--");
        let mut paths = vec![file.path.as_path()];
        if let Some(old) = file.old.as_deref() {
            paths.push(old);
        }
        let raw = git(root, &args, &paths)?;
        if raw.is_empty() {
            return Err(STALE);
        }
        String::from_utf8(raw).map_err(|_| "This diff contains non-UTF-8 text.")?
    };
    let review = patch::Review::parse(text.clone())?;
    Ok((text, review))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_file_can_have_two_distinct_diffs() {
        let data = b"# branch.head topic\0\
        1 MM N... 100644 100644 100644 abc def src/layout.rs\0\
        2 RM N... 100644 100644 100644 abc def R100 src/new name.rs\0src/old name.rs\0\
        ? :-[notes]\t\xff\n\0";
        let snapshot = parse("/repo".into(), data).unwrap();
        assert_eq!(snapshot.branch, "topic");
        let entries = snapshot.entries;
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].group, Group::Worktree);
        assert_eq!(entries[0].path, entries[2].path);
        assert_eq!(entries[2].group, Group::Staged);
        assert_eq!(entries[1].old, None);
        assert_eq!(entries[3].title(), "src/old name.rs → src/new name.rs");
        assert_eq!(entries[4].path.as_os_str().as_bytes(), b":-[notes]\t\xff\n");
        assert!(!entries[4].title().contains(['\t', '\n']));
    }
    #[test]
    fn conflicts_have_their_own_row() {
        let data = b"u UU N... 100644 100644 100644 100644 aa bb cc directory/conflicted file\0";
        let rows = parse("/repo".into(), data).unwrap().entries;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].group, Group::Conflict);
        assert_eq!(rows[0].title(), "directory/conflicted file");
    }
    #[test]
    fn malformed_or_unsafe_paths_are_rejected() {
        for data in [
            b"? ../notes".as_slice(),
            b"? /notes",
            b"1 A",
            b"2 R. N... a b c d e R100 new\0",
        ] {
            assert!(parse("/repo".into(), data).is_err());
        }
        let name = OsStr::from_bytes(b"draft\t\"\\\xff");
        assert_eq!(quote("a", Path::new(name)), r#""a/draft\011\"\\\377""#);
    }
}
