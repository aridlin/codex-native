//! Commit exactly the staged patch reviewed in the dialog. The normal
//! Git commit command needs its real identity, signing and hook settings.
//! The deliberately isolated staging helper is unsuitable for this.
use super::{Result, git, label, scan};
use crate::patch;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const STALE: &str = "The branch, identity or staged changes changed. Review again.";
const UNSUPPORTED: &str = "Use Git directly for this repository layout.";
const BUSY: &str = "Another Git operation is in progress. Finish it first.";
const HOOKS: &str = "This repository uses Git hooks or filters. Commit in Git to run them.";
const FAILED: &str = "Git could not confirm the commit. Check git log and refresh before retrying.";
const IDENTITY: &str = "Set your Git user.name and user.email before committing.";
const MAX_INDEX: u64 = 64 * 1024 * 1024;
const DIFF: &[&str] = &[
    "diff",
    "--cached",
    "--no-ext-diff",
    "--no-textconv",
    "--full-index",
    "--no-color",
    "--ignore-submodules=none",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--no-renames",
    "-O/dev/null",
    "--",
];

fn command(root: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C.UTF-8")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .args([
            "-k",
            "1",
            "12",
            "/usr/bin/git",
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "user.useConfigOnly=true",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=true",
            "-c",
            "diff.relative=false",
        ]);
    #[cfg(not(test))]
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(test)]
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    cmd
}
fn read(root: &Path, args: &[&str], index: Option<&Path>) -> Result<Vec<u8>> {
    let mut cmd = command(root);
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    let mut child = cmd.args(args).spawn().map_err(|_| FAILED)?;
    let mut bytes = vec![];
    let result = child
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(patch::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    let status = child.wait().map_err(|_| FAILED)?;
    if bytes.len() > patch::MAX_BYTES {
        return Err(super::TOO_BIG);
    }
    if status.success() && result.is_ok() {
        Ok(bytes)
    } else {
        Err(FAILED)
    }
}

fn identity(root: &Path, variable: &str) -> Result<String> {
    let raw = read(root, &["var", variable], None).map_err(|_| IDENTITY)?;
    let text = std::str::from_utf8(&raw).map_err(|_| IDENTITY)?;
    // Exclude the timestamp, include both name and e-mail.
    let id = text.trim().rsplitn(3, ' ').nth(2).ok_or(IDENTITY)?;
    if !id.ends_with('>') || id.len() > 512 || label(Path::new(id)) != id {
        return Err(IDENTITY);
    }
    Ok(id.into())
}

fn check(root: &Path) -> Result<(u64, u64)> {
    let dir = root.join(".git");
    let info = dir.symlink_metadata().map_err(|_| UNSUPPORTED)?;
    if !info.is_dir()
        || root.canonicalize().as_deref().ok() != Some(root)
        || info.uid() != unsafe { libc::geteuid() }
        || info.mode() & 0o022 != 0
    {
        return Err(UNSUPPORTED);
    }
    for name in [
        "commondir",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "BISECT_LOG",
        "SQUASH_MSG",
        "index.lock",
        "HEAD.lock",
    ] {
        if !matches!(dir.join(name).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Err(BUSY);
        }
    }
    for name in [
        "HEAD",
        "config",
        "COMMIT_EDITMSG",
        "index",
        "logs",
        "refs",
        "objects",
        "hooks",
    ] {
        let path = dir.join(name);
        if let Ok(meta) = path.symlink_metadata()
            && (meta.is_symlink() || (!meta.is_dir() && (!meta.is_file() || meta.nlink() != 1)))
        {
            return Err(UNSUPPORTED);
        }
    }
    let names = read(
        root,
        &["config", "--includes", "--name-only", "--null", "--list"],
        None,
    )?;
    if names.split(|&v| v == 0).any(|k| {
        k == b"core.hookspath"
            || k.starts_with(b"hook.")
            || k.starts_with(b"filter.") && (k.ends_with(b".process") || k.ends_with(b".clean"))
    }) {
        return Err(HOOKS);
    }
    if read(
        root,
        &[
            "config",
            "--bool",
            "--default=false",
            "--get",
            "commit.gpgsign",
        ],
        None,
    )? != b"false\n"
    {
        return Err("Signing is enabled. Commit with Git to sign this change.");
    }
    if dir.join("hooks").try_exists().map_err(|_| HOOKS)? {
        for entry in fs::read_dir(dir.join("hooks")).map_err(|_| HOOKS)? {
            let path = entry.map_err(|_| HOOKS)?.path();
            if path.extension().is_none_or(|v| v != "sample")
                && path.metadata().map_err(|_| HOOKS)?.permissions().mode() & 0o111 != 0
            {
                return Err(HOOKS);
            }
        }
    }
    Ok((info.dev(), info.ino()))
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) struct Plan {
    pub root: PathBuf,
    pub branch: String,
    pub author: String,
    pub committer: String,
    dir: (u64, u64),
    head: String,
    patch: String,
}

struct Index(PathBuf);
impl Drop for Index {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
impl Index {
    // An external git add during commit must never silently include another file.
    // Use a private copy so even a concurrent restage stays in the real index.
    fn copy(root: &Path) -> Result<Self> {
        let git_dir = root.join(".git");
        let mut source = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(git_dir.join("index"))
            .map_err(|_| STALE)?;
        let info = source.metadata().map_err(|_| STALE)?;
        if !info.is_file() || info.len() > MAX_INDEX {
            return Err(UNSUPPORTED);
        }
        let path = git_dir.join(format!(
            "codex-native-{}.index",
            gtk::glib::uuid_string_random()
        ));
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| FAILED)?;
        let copy = Self(path);
        if std::io::copy(&mut (&mut source).take(MAX_INDEX + 1), &mut out).map_err(|_| FAILED)?
            != info.len()
        {
            return Err(STALE);
        }
        Ok(copy)
    }
}

impl Plan {
    fn snapshot(root: &Path) -> Result<Self> {
        let dir = check(root)?;
        let current = scan(root)?;
        if current.root != root || current.branch.is_empty() || current.branch == "(detached)" {
            return Err("Check out a branch and open the repository root to commit.");
        }
        if current
            .entries
            .iter()
            .any(|e| e.group == super::Group::Conflict)
        {
            return Err("Resolve conflicts before committing.");
        }
        let author = identity(root, "GIT_AUTHOR_IDENT")?;
        let committer = identity(root, "GIT_COMMITTER_IDENT")?;
        let raw = read(root, DIFF, None)?;
        if raw.is_empty() {
            return Err("No staged changes. Stage a file and try again.");
        }
        let patch = String::from_utf8(raw)
            .map_err(|_| "This patch contains non-UTF-8 text. Commit in Git.")?;
        Ok(Self {
            root: root.into(),
            branch: current.branch,
            author,
            committer,
            head: current.head,
            dir,
            patch,
        })
    }
    pub fn prepare(root: &Path, branch: &str, head: &str) -> Result<(Self, patch::Review)> {
        let plan = Self::snapshot(root)?;
        if plan.branch != branch || plan.head != head {
            return Err(STALE);
        }
        let review = patch::Review::parse(plan.patch.clone())?;
        Ok((plan, review))
    }
    pub fn valid(message: &str) -> bool {
        !message.trim().is_empty() && message.len() <= 8192 && !message.contains('\0')
    }
    pub fn commit(self, message: &str) -> Result<String> {
        if !Self::valid(message) {
            return Err("Enter a commit message of up to 8 KiB.");
        }
        let root = &self.root;
        if Self::snapshot(root)? != self {
            return Err(STALE);
        }
        let index = Index::copy(root)?;
        if read(root, DIFF, Some(&index.0))? != self.patch.as_bytes()
            || Self::snapshot(root)? != self
        {
            return Err(STALE);
        }
        let mut child = command(root)
            .env("GIT_INDEX_FILE", &index.0)
            .args(["commit", "--quiet", "--cleanup=verbatim", "--file=-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| FAILED)?;
        let result = child
            .stdin
            .take()
            .ok_or(FAILED)?
            .write_all(format!("{}\n", message.trim()).as_bytes());
        if !child.wait().map_err(|_| FAILED)?.success() || result.is_err() {
            return Err(FAILED);
        }
        let line = git(root, &["rev-list", "--parents", "-1", "HEAD"], &[])?;
        let mut parts = std::str::from_utf8(&line)
            .map_err(|_| FAILED)?
            .split_whitespace();
        let id = parts.next().ok_or(FAILED)?;
        let parent = (self.head != "(initial)").then_some(self.head.as_str());
        if parts.next() != parent || parts.next().is_some() || !super::index::oid(id) {
            return Err(FAILED);
        }
        Ok(format!(
            "Committed {} locally on {}",
            &id[..10],
            self.branch
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    struct Repo(PathBuf);
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    impl Repo {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("codex-commit-{}", gtk::glib::uuid_string_random()));
            fs::create_dir(&root).unwrap();
            let repo = Self(root);
            repo.run(&["init", "--template=", "--quiet", "-b", "topic"]);
            repo.run(&["config", "user.name", "Test Author"]);
            repo.run(&["config", "user.email", "demo@example.invalid"]);
            repo.stage("memo", "one\n");
            repo
        }
        fn run(&self, args: &[&str]) -> Vec<u8> {
            git(&self.0, args, &[]).unwrap()
        }
        fn stage(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
            self.run(&["add", "--", name]);
        }
        fn review(&self) -> Plan {
            let s = scan(&self.0).unwrap();
            Plan::prepare(&self.0, &s.branch, &s.head).unwrap().0
        }
    }

    #[test]
    fn history_reads_stored_trees_even_after_the_branch_moves() {
        use super::super::history::recent;
        let r = Repo::new();
        let latest = || recent(&scan(&r.0).unwrap()).unwrap();
        assert!(latest().is_empty());
        r.run(&["commit", "-qm", "Write first note"]);
        r.stage("memo", "two\n");
        r.stage("other", "visible\n");
        r.run(&["commit", "-qm", "Revise the note"]);
        let previous = latest();
        assert_eq!(previous.len(), 2);
        r.run(&["commit", "-q", "--allow-empty", "-m", "New tip"]);
        r.stage("memo", "three\n");
        fs::write(r.0.join("memo"), "four\n").unwrap();
        let index = fs::read(r.0.join(".git/index")).unwrap();
        assert!(latest()[0].patch(&r.0).unwrap().is_none());
        let (patch, info) = previous[0].patch(&r.0).unwrap().unwrap();
        assert!(info.summary().starts_with("2 files"));
        assert!(patch.contains("-one\n+two\n"));
        assert!(!patch.contains("three") && !patch.contains("four"));
        let (first, _) = previous[1].patch(&r.0).unwrap().unwrap();
        assert!(first.contains("--- /dev/null\n") && first.contains("+one\n"));
        assert_eq!(fs::read(r.0.join(".git/index")).unwrap(), index);
        assert_eq!(fs::read(r.0.join("memo")).unwrap(), b"four\n");
    }
    #[test]
    fn history_compares_merges_to_the_first_parent_and_excludes_shallow_roots() {
        use super::super::history::recent;
        let r = Repo::new();
        r.run(&["commit", "-qm", "Start"]);
        r.run(&["checkout", "-qb", "side"]);
        r.stage("side-note", "side\n");
        r.run(&["commit", "-qm", "Write on the side"]);
        r.run(&["checkout", "-q", "topic"]);
        r.stage("main-note", "main\n");
        r.run(&["commit", "-qm", "On topic"]);
        r.run(&["merge", "-qm", "Join", "side"]);
        let commits = recent(&scan(&r.0).unwrap()).unwrap();
        let top = &commits[0];
        assert!(top.detail().contains("first parent"));
        let (patch, _) = top.patch(&r.0).unwrap().unwrap();
        assert!(patch.contains("+side\n") && !patch.contains("main-note"));
        fs::write(r.0.join(".git/shallow"), format!("{}\n", top.id)).unwrap();
        let shallow = recent(&scan(&r.0).unwrap()).unwrap();
        assert_eq!(shallow.len(), 1);
        assert!(shallow[0].patch(&r.0).err().unwrap().contains("shallow"));
    }

    #[test]
    fn commits_only_reviewed_index_and_leaves_working_files_in_place() {
        let r = Repo::new();
        let first = r.review();
        assert_eq!(first.author, "Test Author <demo@example.invalid>");
        first.commit("First\n\nBody with # and –").unwrap();
        assert_eq!(r.run(&["log", "-1", "--format=%s"]), b"First\n");
        r.stage("memo", "two\n");
        r.stage("archive", "three\n");
        let p = r.review();
        fs::write(r.0.join("memo"), "four\n").unwrap();
        fs::write(r.0.join("untracked"), "five\n").unwrap();
        let index = fs::read(r.0.join(".git/index")).unwrap();
        p.commit("Local update").unwrap();
        assert_eq!(fs::read(r.0.join(".git/index")).unwrap(), index);
        assert_eq!(r.run(&["show", "HEAD:memo"]), b"two\n");
        assert_eq!(r.run(&["show", "HEAD:archive"]), b"three\n");
        assert_eq!(r.run(&["status", "--short"]), b" M memo\n?? untracked\n");
        assert_eq!(fs::read(r.0.join("memo")).unwrap(), b"four\n");
        assert!(!fs::read_dir(r.0.join(".git")).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("codex-native-")
        }));
    }

    #[test]
    fn refuses_changed_branch_author_and_same_looking_binary_patch() {
        let r = Repo::new();
        r.stage("memo", "a\0b");
        let plan = r.review();
        r.stage("memo", "a\0c");
        assert_eq!(plan.commit("Stale"), Err(STALE));
        let plan = r.review();
        r.run(&["branch", "-m", "next"]);
        assert_eq!(plan.commit("Stale"), Err(STALE));
        let plan = r.review();
        r.run(&["config", "user.name", "Another Author"]);
        assert_eq!(plan.commit("Stale"), Err(STALE));
        assert!(r.run(&["rev-list", "--all"]).is_empty());
    }
    #[test]
    fn hooks_signing_in_progress_operations_and_overwrites_require_external_git() {
        let r = Repo::new();
        let plan = r.review();
        let path = r.0.join(".git/hooks");
        fs::create_dir(&path).unwrap();
        let hook = path.join("pre-commit");
        fs::write(&hook, b"#!/bin/sh\ntouch marker\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(plan.commit("Hooked"), Err(HOOKS));
        assert!(!r.0.join("marker").exists());
        fs::remove_file(hook).unwrap();
        let plan = r.review();
        r.run(&["config", "commit.gpgSign", "true"]);
        assert!(plan.commit("Signed").unwrap_err().contains("Signing"));
        r.run(&["config", "commit.gpgSign", "false"]);
        let merge = r.0.join(".git/MERGE_HEAD");
        fs::write(&merge, "pending").unwrap();
        assert_eq!(check(&r.0), Err(BUSY));
        fs::remove_file(merge).unwrap();
        symlink(r.0.join("memo"), r.0.join(".git/COMMIT_EDITMSG")).unwrap();
        assert_eq!(check(&r.0), Err(UNSUPPORTED));
        assert!(r.run(&["rev-list", "--all"]).is_empty());
    }
    #[test]
    fn message_requires_user_text_and_is_bounded() {
        assert!(!Plan::valid(" \t\n"));
        assert!(!Plan::valid(&"a".repeat(8193)));
        assert!(Plan::valid("A short subject\n\nBody"));
    }
}
