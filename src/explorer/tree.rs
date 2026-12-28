//! An in-memory file-name snapshot scoped to the current folder. Scanning
//! and filtering both run in workers. Never read or cache file contents.
use super::{Entry, Patterns, Root, fd, pin};
use std::{
    fs::{self, File},
    path::Path,
    sync::{Arc, Weak},
};

const MAX_VISITS: usize = 50_000;
const MAX_DEPTH: usize = 32;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESULTS: usize = 1_000;
const OMIT: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
];

#[derive(Default)]
pub(super) struct Index {
    pub(super) files: Vec<Entry>,
    visits: usize,
    bytes: usize,
    pub(super) skipped: usize,
    partial: bool,
    full: bool,
}

impl Index {
    pub(super) fn incomplete(&self) -> bool {
        self.full || self.partial
    }

    pub fn build(
        root: &Root,
        dir: &Path,
        hidden: bool,
        ticket: Weak<()>,
    ) -> Result<Arc<Self>, String> {
        let handle = root.entry(dir)?;
        let mut index = Self::default();
        index.visit(&handle, "", 0, hidden, &ticket)?;
        if ticket.strong_count() == 0 {
            return Err("File search closed.".into());
        }
        index
            .files
            .sort_unstable_by(|a, b| a.lower.cmp(&b.lower).then_with(|| a.name.cmp(&b.name)));
        Ok(Arc::new(index))
    }

    fn visit(
        &mut self,
        handle: &File,
        prefix: &str,
        depth: usize,
        hidden: bool,
        ticket: &Weak<()>,
    ) -> Result<(), String> {
        let base = fd(handle);
        let mut dirs = Vec::new();
        for entry in fs::read_dir(&base).map_err(|e| e.to_string())? {
            if ticket.strong_count() == 0 || self.visits == MAX_VISITS {
                self.full = true;
                return Ok(());
            }
            self.visits += 1;
            let Some((name, folder)) = entry.ok().and_then(super::inspect) else {
                self.skipped += 1;
                continue;
            };
            if !hidden && name.starts_with('.') {
                continue;
            }
            if folder {
                if OMIT.contains(&name.as_str()) {
                    self.skipped += 1;
                } else if depth == MAX_DEPTH {
                    self.partial = true;
                } else {
                    dirs.push(name);
                }
                continue;
            }
            let name = format!("{prefix}{name}");
            let lower = name.to_lowercase();
            self.bytes += name.len() + lower.len();
            if self.bytes > MAX_BYTES {
                self.full = true;
                return Ok(());
            }
            self.files.push(Entry {
                name,
                lower,
                folder,
                hit: None,
            });
        }
        dirs.sort_unstable();
        for name in dirs {
            if self.full || ticket.strong_count() == 0 {
                break;
            }
            // Revalidate after listing. A directory can be replaced by a link
            // between read_dir and descent. O_PATH | O_NOFOLLOW pins the leaf.
            let Ok(child) = pin(&base.join(&name)) else {
                self.skipped += 1;
                continue;
            };
            if !child.metadata().is_ok_and(|m| m.is_dir())
                || self
                    .visit(
                        &child,
                        &format!("{prefix}{name}/"),
                        depth + 1,
                        hidden,
                        ticket,
                    )
                    .is_err()
            {
                self.skipped += 1;
            }
        }
        Ok(())
    }

    pub fn search(
        &self,
        needle: &str,
        patterns: &Patterns,
        ticket: &Weak<()>,
    ) -> (Vec<Entry>, String) {
        let mut hits = [vec![], vec![], vec![], vec![]];
        let mut count = 0;
        for entry in &self.files {
            // A new keystroke invalidates the previous filter worker. Never
            // let expensive patterns build a backlog on a large index.
            if ticket.strong_count() == 0 {
                return Default::default();
            }
            let path = &entry.lower;
            if !path.contains(needle) || !patterns.accepts(path) {
                continue;
            }
            let file = path.rsplit('/').next().unwrap_or(path);
            let rank = if file == needle {
                0
            } else if file.starts_with(needle) {
                1
            } else if file.contains(needle) {
                2
            } else {
                3
            };
            count += 1;
            if hits[rank].len() < MAX_RESULTS {
                hits[rank].push(entry);
            }
        }
        let rows = hits
            .into_iter()
            .flatten()
            .take(MAX_RESULTS)
            .cloned()
            .collect();
        let mut status = if count > MAX_RESULTS {
            format!("First {MAX_RESULTS} of {count}")
        } else if count == 1 {
            "1 file".into()
        } else {
            format!("{count} files")
        };
        if self.incomplete() {
            status.push_str(" · partial scan");
        }
        if self.skipped > 0 {
            status.push_str(&format!(" · {} skipped", self.skipped));
        }
        (rows, status)
    }
}

pub(super) fn tooltip(status: &str) -> String {
    format!(
        "{status}\nScans up to {MAX_VISITS} entries, {MAX_DEPTH} levels and {} MiB of paths.\nSkips links, special or unreadable entries and these folders\n{}",
        MAX_BYTES / (1024 * 1024),
        OMIT.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn most_relevant_files_survive_result_limit() {
        let mut index = Index::default();
        for n in 0..MAX_RESULTS {
            let name = format!("art/{n}.svg");
            index.files.push(Entry {
                lower: name.clone(),
                name,
                folder: false,
                hit: None,
            });
        }
        for path in ["x/charts.svg", "y/artwork.svg", "z/art"] {
            index.files.push(Entry {
                lower: path.into(),
                name: path.into(),
                folder: false,
                hit: None,
            });
        }
        let guard = Arc::new(());
        let ticket = Arc::downgrade(&guard);
        let (rows, status) = index.search("art", &Patterns::default(), &ticket);
        assert_eq!(rows.len(), MAX_RESULTS);
        assert_eq!(rows[0].name, "z/art");
        assert_eq!(rows[1].name, "y/artwork.svg");
        assert_eq!(rows[2].name, "x/charts.svg");
        assert_eq!(status, "First 1000 of 1003");
        let (rows, status) = index.search("", &Patterns::parse("!art/**").unwrap(), &ticket);
        assert_eq!(rows.len(), 3);
        assert_eq!(status, "3 files");
        let (rows, _) = index.search("art", &Patterns::parse("y/*.svg").unwrap(), &ticket);
        assert_eq!(rows[0].name, "y/artwork.svg");
        assert_eq!(rows.len(), 1);
        drop(guard);
        assert!(index.search("", &Patterns::default(), &ticket).0.is_empty());
    }
}
