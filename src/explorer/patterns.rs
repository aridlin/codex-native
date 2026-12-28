//! File patterns operate on lowercased names already in the index. They
//! never open paths, alter traversal or follow links.
#[derive(Default)]
pub(super) struct Patterns {
    rules: Vec<Rule>,
    has_include: bool,
}

struct Rule {
    exclude: bool,
    folders: Option<String>,
    file: String,
}

impl Patterns {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut patterns = Self::default();
        if text.chars().take(257).count() > 256 || text.chars().any(super::unsafe_char) {
            return Err("Use one filter line up to 256 characters");
        }
        if text.trim().is_empty() {
            return Ok(patterns);
        }
        for field in text.split(',').map(str::trim) {
            if patterns.rules.len() == 16 {
                return Err("Use at most 16 file patterns");
            }
            let exclude = field.starts_with('!');
            let pattern = field.strip_prefix('!').unwrap_or(field).trim();
            if pattern.is_empty() {
                return Err("Enter a pattern after each comma or !");
            }
            let relative = pattern.strip_prefix("./").unwrap_or(pattern);
            let mut path = relative.to_lowercase();
            if path.ends_with('/') {
                path.push_str("**");
            }
            if path.split('/').any(|p| matches!(p, "" | "." | "..")) {
                return Err("Use paths relative to this folder");
            }
            if path.split('/').any(|p| p != "**" && p.contains("**")) {
                return Err("Use ** as a whole folder, like src/**/*.rs");
            }
            if path == "**" || path.ends_with("/**") {
                path.push_str("/*");
            }
            let (folders, file) = match path.rsplit_once('/') {
                Some((dirs, file)) => (Some(dirs.to_owned()), file),
                None if pattern.starts_with("./") => (Some(String::new()), path.as_str()),
                None => (None, path.as_str()),
            };
            patterns.has_include |= !exclude;
            patterns.rules.push(Rule {
                exclude,
                folders,
                file: file.into(),
            });
        }
        Ok(patterns)
    }

    pub fn accepts(&self, lower: &str) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        let (folders, file) = lower.rsplit_once('/').unwrap_or(("", lower));
        let mut allowed = !self.has_include;
        for rule in &self.rules {
            if component(&rule.file, file)
                && rule.folders.as_ref().is_none_or(|dirs| {
                    matches_pattern(
                        dirs.split_terminator('/'),
                        folders.split_terminator('/'),
                        "**",
                        component,
                    )
                })
            {
                if rule.exclude {
                    return false;
                }
                allowed = true;
            }
        }
        allowed
    }
}

fn component(pattern: &str, name: &str) -> bool {
    matches_pattern(pattern.chars(), name.chars(), '*', |p, c| {
        p == '?' || p == c
    })
}

// Match both levels of the glob in constant space. Only the most recent
// wildcard needs to grow on mismatch. No recursive wildcard expansion.
fn matches_pattern<T: Copy + PartialEq>(
    mut pattern: impl Iterator<Item = T> + Clone,
    mut input: impl Iterator<Item = T> + Clone,
    star: T,
    equal: impl Fn(T, T) -> bool,
) -> bool {
    let mut retry = None;
    loop {
        match pattern.next() {
            Some(p) if p == star => {
                retry = Some((pattern.clone(), input.clone()));
                continue;
            }
            Some(p) if input.next().is_some_and(|v| equal(p, v)) => continue,
            None if input.next().is_none() => return true,
            _ => {}
        }
        let Some((rest, tail)) = retry.as_mut() else {
            return false;
        };
        if tail.next().is_none() {
            return false;
        }
        pattern = rest.clone();
        input = tail.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_any_exclude_always_and_unicode() {
        let patterns = Patterns::parse("*.Rs, Ż?łw*, !**/tests/**, !*.tmp.rs").unwrap();
        for path in ["a.rs", "src/a.rs", "src/żółw", "żółwie.txt"] {
            assert!(patterns.accepts(path), "{path}");
        }
        for path in [
            "tests/b.rs",
            "src/lib/tests/b.rs",
            "c.tmp.rs",
            "a.txt",
            "żłw",
        ] {
            assert!(!patterns.accepts(path), "{path}");
        }
        let rules = Patterns::parse("!dist/, !*.bak").unwrap();
        assert!(rules.accepts("dist"));
        assert!(!rules.accepts("dist/log.txt"));
        assert!(rules.accepts("vendor/dist/log.txt"));
        assert!(!rules.accepts("vendor/log.bak"));
        assert!(!Patterns::parse("!a.rs, *.rs").unwrap().accepts("a.rs"));
    }

    #[test]
    fn anchored_paths_and_globstar() {
        let root = Patterns::parse("./*.md").unwrap();
        assert!(root.accepts("a.md"));
        assert!(!root.accepts("src/a.md"));
        let nested = Patterns::parse("src/*/test?.rs").unwrap();
        assert!(nested.accepts("src/a/test5.rs"));
        assert!(!nested.accepts("src/test5.rs"));
        assert!(!nested.accepts("src/a/b/test5.rs"));
        let recursive = Patterns::parse("src/**/unit/**/*.rs").unwrap();
        assert!(recursive.accepts("src/unit/a.rs"));
        assert!(recursive.accepts("src/a/b/unit/c/d/a.rs"));
        assert!(!recursive.accepts("other/src/a/unit/a.rs"));
        assert!(!recursive.accepts("src/u/a.rs"));
        assert!(component("*ab*ab?c", "abaaababxc"));
        assert!(!component("*a*a*a*a*a*a*b", &"a".repeat(240)));
    }

    #[test]
    fn blank_resets_invalid_never_broadens_search() {
        assert!(Patterns::parse(" ").unwrap().accepts("src/a.rs"));
        for pattern in ["!", "a,,b", "/tmp/*", "../*", "a//b", "src/**.rs", "x\ny"] {
            assert!(Patterns::parse(pattern).is_err(), "{pattern}");
        }
        assert!(Patterns::parse(&"x".repeat(257)).is_err());
        assert!(Patterns::parse(&["*.rs"; 17].join(",")).is_err());
    }
}
