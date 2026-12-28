//! List linked checkouts and create a fresh branch at a reviewed commit.
//! Never reuse a directory or reset a branch, even for an empty worktree.
use super::{Result, git, index::oid};
use std::{
    collections::HashSet,
    ffi::OsStr,
    io::ErrorKind,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Component, Path, PathBuf},
};

const BAD: &str = "Could not read the Git worktrees. Refresh to try again.";
const STALE: &str = "The repository or current branch changed. Refresh and review the new commit.";
const FILTERS: &str =
    "This repository uses filters, hooks or conditional configuration. Create the worktree in Git.";
const DEST: &str =
    "Choose a new folder outside the repository, with an existing parent and no links.";
const BRANCH: &str = "Choose a valid new local branch name.";
const FAILED: &str =
    "Could not confirm creation. Check the worktrees and branches in Git before retrying.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub locked: bool,
    pub prunable: bool,
    pub bare: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Overview {
    pub current: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub entries: Vec<Entry>,
    common: PathBuf,
    root_id: (u64, u64),
    common_id: (u64, u64),
}

fn absolute(bytes: &[u8]) -> Result<PathBuf> {
    let path = Path::new(OsStr::from_bytes(bytes));
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(BAD);
    }
    Ok(path.to_owned())
}

fn parse(data: &[u8]) -> Result<Vec<Entry>> {
    // -z leaves paths and lock reasons unquoted, including any newlines.
    let mut fields = data.strip_suffix(b"\0").ok_or(BAD)?.split(|&b| b == 0);
    let mut seen = HashSet::new();
    let mut entries = vec![];
    while let Some(record) = fields.next() {
        let path = absolute(record.strip_prefix(b"worktree ").ok_or(BAD)?)?;
        if !seen.insert(path.clone()) || entries.len() >= 1000 {
            return Err(BAD);
        }
        let mut entry = Entry {
            path,
            branch: None,
            head: String::new(),
            locked: false,
            prunable: false,
            bare: false,
        };
        let next = fields.next().ok_or(BAD)?;
        if next == b"bare" {
            entry.bare = true;
        } else {
            let head =
                std::str::from_utf8(next.strip_prefix(b"HEAD ").ok_or(BAD)?).map_err(|_| BAD)?;
            // Unborn branches have an all-zero object ID.
            if oid(head) {
                entry.head = head.into();
            } else if !matches!(head.len(), 40 | 64) || !head.bytes().all(|v| v == b'0') {
                return Err(BAD);
            }
            let branch = fields.next().ok_or(BAD)?;
            if branch != b"detached" {
                let name = branch
                    .strip_prefix(b"branch refs/heads/")
                    .filter(|s| !s.is_empty())
                    .ok_or(BAD)?;
                entry.branch = Some(std::str::from_utf8(name).map_err(|_| BAD)?.into());
            }
        }
        loop {
            let flag = fields.next().ok_or(BAD)?;
            match flag.split(|&v| v == b' ').next() {
                _ if flag.is_empty() => break,
                Some(b"locked") => entry.locked = true,
                Some(b"prunable") => entry.prunable = true,
                _ => return Err(BAD),
            }
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn directory_id(path: &Path) -> Result<(u64, u64)> {
    let info = path.symlink_metadata().map_err(|_| BAD)?;
    if !info.is_dir() || path.canonicalize().as_deref().ok() != Some(path) {
        return Err(BAD);
    }
    Ok((info.dev(), info.ino()))
}

pub(crate) fn list(folder: &Path) -> Result<Overview> {
    let directory = |arg| {
        let bytes = git(folder, &["rev-parse", "--path-format=absolute", arg], &[])
            .map_err(|_| super::NO_REPO)?;
        absolute(bytes.strip_suffix(b"\n").ok_or(BAD)?)
    };
    let current = directory("--show-toplevel")?;
    if !folder.starts_with(&current) || folder.canonicalize().as_deref().ok() != Some(folder) {
        return Err(BAD);
    }
    let common = directory("--git-common-dir")?;
    let root_id = directory_id(&current)?;
    let common_id = directory_id(&common)?;
    let entries = parse(&git(
        &current,
        &["worktree", "list", "--porcelain", "-z"],
        &[],
    )?)?;
    let here = entries
        .iter()
        .find(|e| e.path == current && !e.bare && !e.prunable)
        .ok_or(BAD)?;
    Ok(Overview {
        current,
        head: here.head.clone(),
        branch: here.branch.clone(),
        entries,
        common,
        root_id,
        common_id,
    })
}

/// A listed checkout might disappear, move, or be replaced while its row
/// is visible. A locked worktree can still be opened for normal work.
pub(crate) fn resolve(baseline: &Overview, entry: &Entry) -> Result<PathBuf> {
    if entry.bare || entry.prunable || !baseline.entries.contains(entry) {
        return Err("Select an available working tree.");
    }
    let target = list(&entry.path).map_err(|_| STALE)?;
    if entry.path != target.current
        || target.common != baseline.common
        || target.common_id != baseline.common_id
        || !target.entries.contains(entry)
    {
        return Err(STALE);
    }
    Ok(target.current)
}

fn validate_destination(view: &Overview, dest: &Path) -> Result<()> {
    let parent = dest.parent().ok_or(DEST)?;
    if !dest.is_absolute()
        || dest
            .components()
            .any(|c| c == Component::ParentDir || c.as_os_str() == ".git")
        || parent.canonicalize().as_deref().ok() != Some(parent)
        || !parent.is_dir()
        || !matches!(dest.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
        || dest.starts_with(&view.common)
        || view
            .entries
            .iter()
            .any(|e| dest.starts_with(&e.path) || e.path.starts_with(dest))
    {
        return Err(DEST);
    }
    Ok(())
}

fn validate_branch(view: &Overview, branch: &str) -> Result<()> {
    if branch.is_empty()
        || branch.len() > 4096
        || branch.starts_with(['-', '/'])
        || branch.starts_with("refs/")
        || matches!(branch, "@" | "HEAD")
        || super::label(Path::new(branch)) != branch
        || git(
            &view.current,
            &["check-ref-format", "--branch", branch],
            &[],
        )
        .as_deref()
            != Ok(format!("{branch}\n").as_bytes())
    {
        return Err(BRANCH);
    }
    if view
        .entries
        .iter()
        .any(|e| e.branch.as_deref() == Some(branch))
        || !git(
            &view.current,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                &format!("refs/heads/{branch}"),
            ],
            &[],
        )?
        .is_empty()
    {
        return Err("That branch already exists. Choose a new name.");
    }
    Ok(())
}

fn check_checkout(view: &Overview, branch: &str) -> Result<()> {
    // The isolated Git runner disables hooksPath and global config. On-branch
    // includes can still change filter and hook settings in the new checkout.
    let keys = git(
        &view.current,
        &["config", "--includes", "--name-only", "--null", "--list"],
        &[],
    )?;
    if keys.split(|&b| b == 0).any(|k| {
        k.starts_with(b"filter.")
            || k.starts_with(b"hook.")
            || k.starts_with(b"includeif.")
            || k == b"core.worktree"
    }) {
        return Err(FILTERS);
    }
    let prefixes = [
        view.current.join(".git"),
        view.common.join("config"),
        view.common.join("worktrees"),
        view.common.join("refs/heads").join(branch),
        view.common.join("logs/refs/heads").join(branch),
    ];
    for path in prefixes.iter().flat_map(|p| {
        p.ancestors()
            .take_while(|q| *q != view.common && *q != view.current)
    }) {
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_symlink() => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err("Use Git directly for this repository layout."),
        }
    }
    Ok(())
}

pub(crate) fn create(
    folder: &Path,
    baseline: &Overview,
    destination: &Path,
    branch: &str,
) -> Result<PathBuf> {
    let view = list(folder)?;
    if view.current != baseline.current
        || view.root_id != baseline.root_id
        || view.common_id != baseline.common_id
        || view.common != baseline.common
        || view.head != baseline.head
        || view.branch != baseline.branch
    {
        return Err(STALE);
    }
    if !oid(&view.head) {
        return Err("Make a first commit before adding a worktree.");
    }
    validate_branch(&view, branch)?;
    check_checkout(&view, branch)?;
    // Reserve a new private folder, since Git also accepts empty existing ones.
    if git(
        &view.current,
        &[
            "--no-replace-objects",
            "rev-parse",
            "--verify",
            "HEAD^{commit}",
        ],
        &[],
    )? != format!("{}\n", view.head).as_bytes()
    {
        return Err(STALE);
    }
    validate_destination(&view, destination)?;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(destination)
        .map_err(|_| DEST)?;
    let reserved = directory_id(destination).map_err(|_| DEST)?;

    // Pin the reviewed commit, even if another tool moves HEAD during checkout.
    // No -B, --force, cleanup or retries. A failed checkout may leave a branch.
    git(
        &view.current,
        &[
            "--no-replace-objects",
            "-c",
            "submodule.recurse=false",
            "worktree",
            "add",
            "--quiet",
            "--no-track",
            "-b",
            branch,
            "--",
        ],
        &[destination, Path::new(&view.head)],
    )
    .map_err(|_| FAILED)?;
    let created = list(destination).map_err(|_| FAILED)?;
    if created.current != destination
        || created.root_id != reserved
        || created.common_id != view.common_id
        || created.head != view.head
        || created.branch.as_deref() != Some(branch)
    {
        return Err(FAILED);
    }
    Ok(created.current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    struct Repo {
        home: PathBuf,
        root: PathBuf,
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.home);
        }
    }
    impl Repo {
        fn new() -> Self {
            let home = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("native-trees-{}", gtk::glib::uuid_string_random()));
            let root = home.join("source");
            fs::create_dir_all(root.join("src")).unwrap();
            git(
                &root,
                &["init", "--template=", "--quiet", "-b", "main"],
                &[],
            )
            .unwrap();
            Self { home, root }
        }
        fn save(&self, text: &str) {
            fs::write(self.root.join("src/note"), text).unwrap();
            git(&self.root, &["add", "--all"], &[]).unwrap();
            git(
                &self.root,
                &[
                    "-c",
                    "user.name=Demo",
                    "-c",
                    "user.email=demo@example.invalid",
                    "commit",
                    "-qm",
                    "Snapshot",
                ],
                &[],
            )
            .unwrap();
        }
        fn view(&self) -> Overview {
            list(&self.root.join("src")).unwrap()
        }
    }

    #[test]
    fn branch_starts_at_committed_head_with_no_source_changes_or_hook_execution() {
        let r = Repo::new();
        let dest = r.home.join("First Łódź");
        let unborn = r.view();
        assert!(unborn.head.is_empty());
        assert!(create(&r.root, &unborn, &dest, "experiment").is_err());
        r.save("committed");
        let hook = r.root.join(".git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\ntouch post-checkout-ran\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
        let file = r.root.join("src/note");
        fs::write(&file, "staged").unwrap();
        git(&r.root, &["add", "--all"], &[]).unwrap();
        fs::write(&file, "unstaged").unwrap();
        fs::write(r.root.join("private"), "untracked").unwrap();
        let index = r.root.join(".git/index");
        let before = fs::read(&index).unwrap();
        let view = r.view();
        assert_eq!(view.branch.as_deref(), Some("main"));
        assert_eq!(
            create(&r.root.join("src"), &view, &dest, "codex/new").unwrap(),
            dest
        );
        assert_eq!(fs::read(&index).unwrap(), before);
        assert_eq!(dest.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::read_to_string(&file).unwrap(), "unstaged");
        assert_eq!(
            fs::read_to_string(dest.join("src/note")).unwrap(),
            "committed"
        );
        assert!(!dest.join("private").exists());
        assert!(!dest.join("post-checkout-ran").exists());
        let linked = list(&dest).unwrap();
        assert_eq!(linked.head, view.head);
        assert_eq!(linked.branch.as_deref(), Some("codex/new"));
        assert_eq!(linked.entries.len(), 2);
        let next = r.home.join("next");
        assert_eq!(create(&dest, &linked, &next, "next").unwrap(), next);
        assert_eq!(r.view().entries.len(), 3);
        assert_eq!(r.view().branch, view.branch);
        assert_eq!(fs::read(&index).unwrap(), before);
    }

    #[test]
    fn resolve_locked_detached_and_missing_then_reject_replaced_target() {
        let r = Repo::new();
        r.save("demo");
        let dest = r.home.join("linked");
        git(
            &r.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                "--lock",
                "--reason",
                "On removable storage",
            ],
            &[&dest],
        )
        .unwrap();
        let view = r.view();
        let row = view.entries.iter().find(|e| e.path == dest).unwrap();
        assert!(row.locked && row.branch.is_none());
        assert_eq!(resolve(&view, row).unwrap(), dest);
        git(&dest, &["switch", "-c", "new-name"], &[]).unwrap();
        assert_eq!(resolve(&view, row), Err(STALE));
        git(&r.root, &["worktree", "unlock"], &[&dest]).unwrap();
        let view = r.view();
        let row = view.entries.iter().find(|e| e.path == dest).unwrap();
        assert_eq!(resolve(&view, row).unwrap(), dest);
        fs::rename(&dest, r.home.join("moved")).unwrap();
        assert_eq!(resolve(&view, row), Err(STALE));
        let stale = r.view();
        let missing = stale.entries.iter().find(|e| e.path == dest).unwrap();
        assert!(missing.prunable);
        assert!(resolve(&stale, missing).is_err());
        // Even a clone with the same branch and commit is a different repo.
        fs::create_dir(&dest).unwrap();
        git(
            &dest,
            &["init", "--template=", "--quiet", "-b", "new-name"],
            &[],
        )
        .unwrap();
        let info = dest.join(".git/objects/info");
        fs::create_dir_all(&info).unwrap();
        fs::write(
            info.join("alternates"),
            format!("{}\n", r.root.join(".git/objects").display()),
        )
        .unwrap();
        git(&dest, &["update-ref", "HEAD", &view.head], &[]).unwrap();
        let replaced = list(&dest).unwrap();
        assert_eq!(replaced.entries[0], *row);
        assert_eq!(resolve(&view, row), Err(STALE));
    }

    #[test]
    fn reject_branch_or_commit_change_and_replaced_repository() {
        let r = Repo::new();
        let dest = r.home.join("new");
        r.save("first");
        let view = r.view();
        git(&r.root, &["switch", "-c", "changed"], &[]).unwrap();
        assert_eq!(create(&r.root, &view, &dest, "trial"), Err(STALE));
        let view = r.view();
        r.save("second");
        assert_eq!(create(&r.root, &view, &dest, "trial"), Err(STALE));
        let view = r.view();
        let original = r.home.join("before");
        fs::rename(&r.root, &original).unwrap();
        fs::create_dir(&r.root).unwrap();
        fs::rename(original.join(".git"), r.root.join(".git")).unwrap();
        assert_eq!(create(&r.root, &view, &dest, "trial"), Err(STALE));
        assert!(!dest.exists());
    }

    #[test]
    fn branch_validation_and_filter_checks_precede_creating_any_files() {
        let r = Repo::new();
        let dest = r.home.join("new");
        r.save("first");
        let view = r.view();
        git(&r.root, &["branch", "taken"], &[]).unwrap();
        for name in [
            "",
            "-x",
            "HEAD",
            "main",
            "taken",
            "refs/heads/a",
            "@{-1}",
            "a..b",
            "new branch",
            "-B",
        ] {
            assert!(create(&r.root, &view, &dest, name).is_err(), "{name}");
            assert!(!dest.exists());
        }
        for key in [
            "filter.demo.smudge",
            "filter.demo.process",
            "hook.demo.command",
            "includeIf.onbranch:trial.path",
        ] {
            git(&r.root, &["config", key, "unused"], &[]).unwrap();
            assert_eq!(create(&r.root, &view, &dest, "trial"), Err(FILTERS));
            git(&r.root, &["config", "--unset", key], &[]).unwrap();
            assert!(!dest.exists());
        }
        assert!(git(&r.root, &["show-ref", "--verify", "refs/heads/trial"], &[]).is_err());
    }

    #[test]
    fn no_reuse_of_empty_folder_link_or_overlapping_path() {
        let r = Repo::new();
        r.save("test");
        let view = r.view();
        fs::create_dir(r.home.join("empty")).unwrap();
        symlink("empty", r.home.join("linked")).unwrap();
        symlink("missing", r.home.join("dangling")).unwrap();
        for dest in [
            "empty",
            "linked/new",
            "dangling",
            "source/new",
            "missing/new",
            "empty/../new",
        ] {
            assert_eq!(
                create(&r.root, &view, &r.home.join(dest), "trial"),
                Err(DEST),
                "{dest}"
            );
        }
        assert!(git(&r.root, &["show-ref", "--verify", "refs/heads/trial"], &[]).is_err());
        assert_eq!(fs::read_dir(r.home.join("empty")).unwrap().count(), 0);
    }

    #[test]
    fn listing_preserves_opaque_paths_and_recognizes_locked_detached_prunable_and_bare() {
        let data = format!(
            "worktree /bare\0bare\0\0worktree /a\nb\0HEAD {}\0detached\0locked reason\nline two\0\0worktree /gone\0HEAD {}\0branch refs/heads/x\0prunable missing\0\0",
            "f".repeat(64),
            "a".repeat(40)
        );
        let rows = parse(data.as_bytes()).unwrap();
        assert!(rows[0].bare);
        assert!(rows[1].locked && rows[1].branch.is_none());
        assert_eq!(rows[1].path, Path::new("/a\nb"));
        assert!(rows[2].prunable);
        assert!(parse(data.trim_end_matches('\0').as_bytes()).is_err());
        assert!(parse(b"worktree ../bad\0bare\0\0").is_err());
        assert!(parse(b"worktree /bad\0HEAD eeee\0detached\0\0").is_err());
    }
}
