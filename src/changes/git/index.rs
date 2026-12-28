//! Explicit staging operations. The worktree is never a write target.
//! update-index receives the reviewed object and mode, not a pathspec to
//! expand or a file to read again after the user has confirmed.
use super::{Entry, Group, Result, git, repository, run, scan};
mod hunks;
use crate::explorer;
pub(crate) use hunks::Hunks;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const STALE: &str = "The file, branch or staging area changed. Refresh and review the new diff.";
const UNSUPPORTED: &str = "This change is available for inspection only.";
const FAILED: &str =
    "Git could not update the staging area. Check for another Git operation and refresh.";
const MAX_FILE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Edit {
    root: PathBuf,
    identity: (u64, u64),
    branch: String,
    head: String,
    entry: Entry,
    content: Option<Blob>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Blob {
    mode: String,
    oid: String,
}

fn regular(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

pub(super) fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

// Pin every component and only pass a regular file descriptor to Git. Honor
// normal repository attributes (e.g. LF conversion), but skip filter drivers.
fn blob(root: &Path, file: &Entry, write: bool) -> Result<Blob> {
    let attr = git(root, &["check-attr", "-z", "filter", "--"], &[&file.path])?;
    if !attr.ends_with(b"\0filter\0unspecified\0") {
        return Err("File uses Git attributes with filters. Stage it in Git.");
    }
    let (_, input) = explorer::Selection::for_path(&root.join(&file.path))
        .and_then(|s| s.open())
        .map_err(|_| UNSUPPORTED)?;
    let info = input.metadata().map_err(|_| STALE)?;
    if info.len() > MAX_FILE {
        return Err("Use Git to stage files larger than 16 MiB.");
    }
    let mut args = vec!["hash-object"];
    if write {
        args.push("-w");
    }
    args.extend(["--stdin", "--path"]);
    let raw = run(root, &args, &[&file.path], input.into())?;
    let hash = std::str::from_utf8(&raw).map_err(|_| STALE)?.trim();
    if !oid(hash) {
        return Err(STALE);
    }
    let mode = if let Some(s) = &file.record {
        if !regular(&s.work_mode) {
            return Err(UNSUPPORTED);
        }
        s.work_mode.clone()
    } else if info.mode() & 0o100 != 0 {
        "100755".into()
    } else {
        "100644".into()
    };
    Ok(Blob {
        mode,
        oid: hash.into(),
    })
}

impl Edit {
    pub fn prepare(root: &Path, branch: &str, head: &str, entry: &Entry) -> Result<Self> {
        if !oid(head) && head != "(initial)" {
            return Err(STALE);
        }
        if repository(root)? != root {
            return Err(STALE);
        }
        let meta = root.metadata().map_err(|_| STALE)?;
        if let Some(record) = &entry.record
            && [&record.head_mode, &record.staged_mode, &record.work_mode]
                .iter()
                .any(|m| m.as_str() != "000000" && !regular(m))
        {
            return Err(UNSUPPORTED);
        }
        let content = match (entry.group, entry.status) {
            (Group::Worktree, 'M' | 'A') | (Group::Untracked, '?') => {
                Some(blob(root, entry, false)?)
            }
            (Group::Worktree, 'D') | (Group::Staged, 'A') => None,
            (Group::Staged, 'M' | 'D' | 'R') => {
                let record = entry.record.as_ref().ok_or(STALE)?;
                if !regular(&record.head_mode)
                    || !oid(&record.head_object)
                    || (entry.status == 'R') != entry.old.is_some()
                {
                    return Err(UNSUPPORTED);
                }
                None
            }
            _ => return Err(UNSUPPORTED),
        };
        Ok(Self {
            root: root.into(),
            identity: (meta.dev(), meta.ino()),
            branch: branch.into(),
            head: head.into(),
            entry: entry.clone(),
            content,
        })
    }
    pub fn unstaging(&self) -> bool {
        self.entry.group == Group::Staged
    }
    pub fn result_label(&self) -> &'static str {
        if self.unstaging() {
            "Unstaged"
        } else {
            "Staged"
        }
    }
    pub fn detail(&self) -> String {
        let prompt = if self.unstaging() {
            if self.entry.old.is_some() {
                "Unstage both sides of this rename. The files on disk stay as they are."
            } else {
                "Remove all staged changes to this file. The file on disk stays as it is."
            }
        } else if self.entry.status == 'D' {
            "Stage the deletion of this file, replacing any changes already staged for it."
        } else if self.entry.record.as_ref().is_some_and(|s| s.xy[0] != b'.') {
            "Replace the staged version with the whole working file, including all its unstaged edits."
        } else {
            "Stage the whole working file for the next commit. No commit will be created."
        };
        format!("{}\n\n{prompt}", self.entry.title())
    }

    fn verify(&self) -> Result<()> {
        let snapshot = scan(&self.root)?;
        if snapshot.root != self.root
            || snapshot.branch != self.branch
            || snapshot.head != self.head
            || !snapshot.entries.contains(&self.entry)
        {
            return Err(STALE);
        }
        Ok(())
    }

    fn recheck(&self, shown: &str) -> Result<()> {
        self.verify()?;
        let root = &self.root;
        let entry = &self.entry;
        if Self::prepare(root, &self.branch, &self.head, entry)? != *self
            || super::diff(root, entry)?.0 != shown
        {
            return Err(STALE);
        }
        Ok(())
    }

    pub fn apply(&self, shown: &str) -> Result<()> {
        self.recheck(shown)?;
        let root = &self.root;
        let entry = &self.entry;
        let path = entry.path.as_path();
        if let Some(content) = &self.content {
            // Even binary changes and edits outside the shown context must
            // match the snapshot. Never stage a newer version by accident.
            if blob(root, entry, true)? != *content {
                return Err(STALE);
            }
        }
        self.verify()?;
        let mut args = vec!["update-index"];
        let mut paths = Vec::new();
        if let Some(content) = &self.content {
            args.extend(["--add", "--cacheinfo", &content.mode, &content.oid]);
            paths.push(path);
        } else if self.unstaging() && entry.status != 'A' {
            let state = entry.record.as_ref().ok_or(STALE)?;
            args.extend(["--add", "--cacheinfo", &state.head_mode, &state.head_object]);
            paths.push(entry.old.as_deref().unwrap_or(path));
            if entry.old.is_some() {
                // Keep both sides in one Git index transaction. Never pass
                // --replace, which can evict unrelated files below a path.
                paths.extend([Path::new("--force-remove"), Path::new("--"), path]);
            }
        } else {
            args.extend(["--force-remove", "--"]);
            paths.push(path);
        }
        git(root, &args, &paths).map_err(|_| FAILED)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    struct Repo(PathBuf);
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    impl Repo {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("codex-staging-{}", gtk::glib::uuid_string_random()));
            fs::create_dir(&path).unwrap();
            let repo = Self(path);
            repo.run(&["init", "--template=", "--quiet", "-b", "main"]);
            repo
        }
        fn run(&self, args: &[&str]) -> Vec<u8> {
            git(&self.0, args, &[]).unwrap()
        }
        fn save(&self) {
            self.run(&["add", "--all"]);
            self.run(&[
                "-c",
                "user.name=Demo",
                "-c",
                "user.email=demo@example.invalid",
                "commit",
                "-qm",
                "Initial",
            ]);
        }
        fn change(&self, group: Group, name: &str) -> (Edit, String) {
            let view = scan(&self.0).unwrap();
            let file = view
                .entries
                .iter()
                .find(|e| e.group == group && e.path == Path::new(name))
                .unwrap();
            let edit = Edit::prepare(&view.root, &view.branch, &view.head, file).unwrap();
            let shown = super::super::diff(&view.root, file).unwrap().0;
            (edit, shown)
        }
    }

    #[test]
    fn stage_and_unstage_exact_hunk_with_offsets_and_existing_staged_edits() {
        let repo = Repo::new();
        let file = repo.0.join(":-[draft] Łódź");
        let source = |first: &str, middle: &str, last: &str| {
            format!(
                "{first}\n{}\n{middle}\n{}\n{last}",
                "owl\n".repeat(12),
                "owl\n".repeat(12)
            )
        };
        fs::write(&file, source("owl", "owl", "owl")).unwrap();
        repo.save();
        fs::write(&file, source("owl", "heron", "owl")).unwrap();
        repo.run(&["add", "--all"]);
        let working = source("owl\nowl\nrobin", "heron", "finch");
        fs::write(&file, &working).unwrap();
        let name = ":-[draft] Łódź";
        let read = || repo.run(&["show", "::-[draft] Łódź"]);
        let (edit, shown) = repo.change(Group::Worktree, name);
        let parts = Hunks::prepare(&edit, &shown).unwrap();
        assert_eq!(parts.len(), 2);
        parts.apply(&edit, &shown, 1).unwrap();
        assert_eq!(read(), source("owl", "heron", "finch").as_bytes());
        let (edit, shown) = repo.change(Group::Staged, name);
        let parts = Hunks::prepare(&edit, &shown).unwrap();
        assert_eq!(parts.len(), 2);
        parts.apply(&edit, &shown, 0).unwrap();
        assert_eq!(read(), source("owl", "owl", "finch").as_bytes());
        assert_eq!(fs::read_to_string(file).unwrap(), working);
    }

    #[test]
    fn reject_hunk_after_worktree_index_or_branch_change() {
        let repo = Repo::new();
        let file = repo.0.join("field");
        let body = |a: &str, b: &str| format!("{a}\n{}{b}\n", "x\n".repeat(12));
        fs::write(&file, body("A", "B")).unwrap();
        repo.save();
        fs::write(&file, body("C", "D")).unwrap();
        repo.run(&["add", "--all"]);
        let changed = body("E", "D");
        fs::write(&file, &changed).unwrap();
        let (edit, shown) = repo.change(Group::Staged, "field");
        let hunks = || Hunks::prepare(&edit, &shown).unwrap();
        let staged = hunks();
        fs::write(&file, body("F", "D")).unwrap();
        assert_eq!(staged.apply(&edit, &shown, 0), Err(STALE));
        assert_eq!(repo.run(&["show", ":field"]), body("C", "D").as_bytes());
        let staged = hunks();
        repo.run(&["add", "field"]);
        assert_eq!(staged.apply(&edit, &shown, 1), Err(STALE));
        let (edit, shown) = repo.change(Group::Staged, "field");
        let parts = Hunks::prepare(&edit, &shown).unwrap();
        repo.run(&["branch", "-m", "renamed"]);
        assert_eq!(parts.apply(&edit, &shown, 0), Err(STALE));
        assert_eq!(repo.run(&["show", ":field"]), body("F", "D").as_bytes());
    }

    #[test]
    fn hunk_lock_failure_and_changed_preview_leave_index_and_working_file_untouched() {
        let repo = Repo::new();
        let file = repo.0.join("notes");
        fs::write(&file, "oak\n").unwrap();
        repo.save();
        fs::write(&file, "pine\n").unwrap();
        let (edit, shown) = repo.change(Group::Worktree, "notes");
        let parts = || Hunks::prepare(&edit, &shown).unwrap();
        assert_eq!(
            parts().apply(&edit, &shown.replace("pine", "lime"), 0),
            Err(STALE)
        );
        let lock = repo.0.join(".git/index.lock");
        fs::write(&lock, "busy").unwrap();
        assert_eq!(parts().apply(&edit, &shown, 0), Err(FAILED));
        assert_eq!(fs::read_to_string(lock).unwrap(), "busy");
        assert_eq!(repo.run(&["show", ":notes"]), b"oak\n");
        assert_eq!(fs::read_to_string(file).unwrap(), "pine\n");
    }

    #[test]
    fn exact_path_keeps_other_staged_changes_and_worktree_intact() {
        let repo = Repo::new();
        let file = repo.0.join("partial");
        fs::write(&file, b"base\n").unwrap();
        repo.save();
        fs::write(&file, b"staged\n").unwrap();
        fs::write(repo.0.join("other"), b"keep\n").unwrap();
        repo.run(&["add", "--all"]);
        fs::write(&file, b"later\n").unwrap();
        let (edit, shown) = repo.change(Group::Worktree, "partial");
        assert!(edit.detail().contains("Replace"));
        edit.apply(&shown).unwrap();
        assert_eq!(repo.run(&["show", ":partial"]), b"later\n");
        let (edit, shown) = repo.change(Group::Staged, "partial");
        edit.apply(&shown).unwrap();
        assert_eq!(repo.run(&["show", ":partial"]), b"base\n");
        assert_eq!(repo.run(&["show", ":other"]), b"keep\n");
        assert_eq!(fs::read(file).unwrap(), b"later\n");
    }

    #[test]
    fn untracked_binary_and_equal_looking_replacements_use_reviewed_bytes() {
        let repo = Repo::new();
        let name = ":-[one]\tŁódź\n.bin";
        let file = repo.0.join(name);
        fs::write(&file, b"old\0").unwrap();
        let (edit, shown) = repo.change(Group::Untracked, name);
        fs::write(&file, b"new\0").unwrap();
        assert_eq!(edit.apply(&shown), Err(STALE));
        assert!(repo.run(&["ls-files"]).is_empty());
        let (edit, shown) = repo.change(Group::Untracked, name);
        edit.apply(&shown).unwrap();
        assert_eq!(
            repo.run(&["ls-files", "-z"]),
            format!("{name}\0").as_bytes()
        );
        let (edit, shown) = repo.change(Group::Staged, name);
        edit.apply(&shown).unwrap();
        assert!(repo.run(&["ls-files"]).is_empty());
        assert_eq!(fs::read(file).unwrap(), b"new\0");
    }

    #[test]
    fn staged_rename_and_deletion_restore_only_index_entries() {
        let repo = Repo::new();
        let name = "-old";
        let new = "--new";
        fs::write(repo.0.join(name), "original\n").unwrap();
        repo.save();
        repo.run(&["mv", "--", name, new]);
        let (edit, shown) = repo.change(Group::Staged, new);
        assert!(edit.detail().contains("both sides"));
        edit.apply(&shown).unwrap();
        assert_eq!(repo.run(&["ls-files", "-z"]), b"-old\0");
        let (delete, shown) = repo.change(Group::Worktree, name);
        delete.apply(&shown).unwrap();
        assert!(repo.run(&["ls-files"]).is_empty());
        let (restore, shown) = repo.change(Group::Staged, name);
        restore.apply(&shown).unwrap();
        assert_eq!(repo.run(&["ls-files", "-z"]), b"-old\0");
        assert!(!repo.0.join(name).exists());
        assert_eq!(fs::read(repo.0.join(new)).unwrap(), b"original\n");
    }

    #[test]
    fn stale_branch_stale_index_and_symlink_are_not_applied() {
        let repo = Repo::new();
        let path = repo.0.join("draft");
        fs::write(&path, "old\n").unwrap();
        repo.save();
        fs::write(&path, "new\n").unwrap();
        let (edit, shown) = repo.change(Group::Worktree, "draft");
        repo.run(&["branch", "-m", "alternate"]);
        assert_eq!(edit.apply(&shown), Err(STALE));
        let (edit, shown) = repo.change(Group::Worktree, "draft");
        repo.run(&["add", "draft"]);
        assert_eq!(edit.apply(&shown), Err(STALE));
        symlink("draft", repo.0.join("alias")).unwrap();
        let view = scan(&repo.0).unwrap();
        let entry = view
            .entries
            .iter()
            .find(|e| e.path == Path::new("alias"))
            .unwrap();
        assert!(Edit::prepare(&view.root, &view.branch, &view.head, entry).is_err());
    }
}
