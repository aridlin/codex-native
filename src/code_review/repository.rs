//! Bounded, read-only local suggestions. Opening the picker must never fetch
//! missing Git objects, prompt for a credential, or change the index.
use std::{
    io::Read,
    process::{Command, Stdio},
};

#[derive(Default)]
pub(super) struct Repository {
    pub root: Option<String>,
    pub current: Option<String>,
    pub bases: Vec<String>,
    pub commits: Vec<(String, String)>,
}

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    const LIMIT: u64 = 512 * 1024;
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "-k",
            "1",
            "3",
            "/usr/bin/git",
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C.UTF-8")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let result = child.stdout.take()?.take(LIMIT + 1).read_to_end(&mut bytes);
    if !child.wait().ok()?.success() || result.is_err() || bytes.len() > LIMIT as usize {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn visible(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'..='\u{200f}')
    })
}

fn branches(refs: &str, current: Option<&str>) -> Vec<String> {
    let mut bases = Vec::new();
    for line in refs.lines() {
        let Some((name, "")) = line.split_once('\t') else {
            continue;
        };
        let Some(branch) = name
            .strip_prefix("refs/heads/")
            .or_else(|| name.strip_prefix("refs/remotes/"))
        else {
            continue;
        };
        if visible(branch)
            && !branch.starts_with('-')
            && Some(branch) != current
            && !bases.iter().any(|b| b == branch)
        {
            bases.push(branch.to_owned());
        }
    }
    // Prefer a conventional integration branch. Keep recency for the rest.
    bases.sort_by_key(|s| match s.as_str() {
        "main" => 0,
        "master" => 1,
        "origin/main" => 2,
        "origin/master" => 3,
        _ => 4,
    });
    bases
}
fn commits(log: &str) -> Vec<(String, String)> {
    log.lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\t')?;
            if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let subject = if visible(subject) {
                subject.chars().take(180).collect::<String>()
            } else {
                String::new()
            };
            Some((sha.to_owned(), format!("{}  {}", &sha[..12], subject)))
        })
        .collect()
}
pub(super) fn read(cwd: &str) -> Repository {
    let Some(root) = git(cwd, &["rev-parse", "--show-toplevel"]).and_then(|s| {
        s.strip_suffix('\n')
            .filter(|v| visible(v))
            .map(str::to_owned)
    }) else {
        return Repository::default();
    };
    let current = git(cwd, &["symbolic-ref", "-q", "--short", "HEAD"])
        .map(|s| s.trim_end().to_owned())
        .filter(|s| visible(s));
    let bases = git(
        cwd,
        &[
            "for-each-ref",
            "--count=1000",
            "--sort=-committerdate",
            "--format=%(refname)%09%(symref)",
            "refs/heads/",
            "refs/remotes/",
        ],
    )
    .map(|s| branches(&s, current.as_deref()))
    .unwrap_or_default();
    let commits = git(
        cwd,
        &[
            "log",
            "-100",
            "--no-show-signature",
            "--no-decorate",
            "--format=%H%x09%s",
            "HEAD",
            "--",
        ],
    )
    .map(|s| commits(&s))
    .unwrap_or_default();
    Repository {
        root: Some(root),
        current,
        bases,
        commits,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_and_symbolic_refs_are_not_base_choices() {
        let refs = "refs/heads/fix\t\nrefs/remotes/origin/HEAD\trefs/remotes/origin/main\nrefs/heads/feature/one\t\nrefs/heads/main\t\nrefs/remotes/origin/main\t\nrefs/heads/-x\t\nrefs/heads/hidden\u{202e}ref\t\nrefs/tags/demo\t\n";
        assert_eq!(
            branches(refs, Some("fix")),
            ["main", "origin/main", "feature/one"]
        );
    }
    #[test]
    fn commit_subject_is_only_a_label() {
        let sha = "a".repeat(40);
        let entries = commits(&format!(
            "nope\tignored\n{sha}\tŁódź\n{sha}\tbad\u{202e}text"
        ));
        assert_eq!(entries[0], (sha, "aaaaaaaaaaaa  Łódź".into()));
        assert!(!entries[1].1.contains("bad"));
    }
}
