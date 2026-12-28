//! Single-hunk index edits. Derive the new blob from exact index bytes, never
//! search for similar text or take a path from the patch. In particular later
//! hunks may be offset by unrelated earlier insertions in the working file.
use super::{Blob, Edit, FAILED, Group, Result, STALE, UNSUPPORTED, blob, git, oid, regular, run};
use crate::patch;
use std::io::Write;
use std::ops::Range;

pub(crate) struct Hunks {
    work: Blob,
    ranges: Vec<Range<usize>>,
}

impl Hunks {
    pub fn prepare(edit: &Edit, shown: &str) -> Option<Self> {
        let entry = &edit.entry;
        let record = entry.record.as_ref()?;
        if entry.status != 'M'
            || !matches!(entry.group, Group::Staged | Group::Worktree)
            || !oid(&record.staged_object)
            || !regular(&record.staged_mode)
            || record.work_mode != record.staged_mode
            || record.head_mode != record.staged_mode
            || !matches!(record.xy[0], b'.' | b'M')
            || shown
                .lines()
                .filter(|line| line.starts_with("diff --git "))
                .count()
                != 1
        {
            return None;
        }
        let mut offsets = shown
            .match_indices("\n@@ -")
            .map(|(i, _)| i + 1)
            .collect::<Vec<_>>();
        let first = *offsets.first()?;
        let header = &shown[..first];
        if !header.contains("\n--- ") || !header.contains("\n+++ ") {
            return None;
        }
        offsets.push(shown.len());
        let ranges = offsets.windows(2).map(|p| p[0]..p[1]).collect();
        let work = match &edit.content {
            Some(data) => data.clone(),
            None => blob(&edit.root, entry, false).ok()?,
        };
        Some(Self { work, ranges })
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn preview(&self, shown: &str, position: usize) -> Option<patch::Review> {
        let header = shown.get(..self.ranges.first()?.start)?;
        let hunk = shown.get(self.ranges.get(position)?.clone())?;
        // Never offer to stage more than the viewer can actually show.
        if header.len() + hunk.len() > 190 * 1024
            || header.lines().count() + hunk.lines().count() > 2499
            || hunk.lines().any(|l| l.len() > 4096)
        {
            return None;
        }
        patch::Review::parse(format!("{header}{hunk}")).ok()
    }

    pub fn apply(self, edit: &Edit, shown: &str, position: usize) -> Result<()> {
        self.preview(shown, position).ok_or(UNSUPPORTED)?;
        edit.recheck(shown)?;
        let entry = &edit.entry;
        let state = entry.record.as_ref().ok_or(STALE)?;
        let root = &edit.root;
        let before = git(root, &["cat-file", "blob", &state.staged_object], &[])?;
        let hunk = shown.get(self.ranges[position].clone()).ok_or(STALE)?;
        let after = splice(&before, hunk, edit.unstaging())?;
        // Use the canonical bytes in the diff and index. Applying line-ending
        // or clean conversions to the staged content a second time is wrong.
        let (reader, mut writer) = std::io::pipe().map_err(|_| FAILED)?;
        let raw = std::thread::scope(|scope| {
            let feeder = scope.spawn(move || writer.write_all(&after));
            let out = run(root, &["hash-object", "-w", "--stdin"], &[], reader.into());
            feeder.join().map_err(|_| FAILED)?.map_err(|_| FAILED)?;
            out
        })?;
        let hash = std::str::from_utf8(&raw).map_err(|_| FAILED)?.trim();
        if !oid(hash) {
            return Err(FAILED);
        }
        if blob(root, entry, false)? != self.work {
            return Err(STALE);
        }
        edit.verify()?;
        git(
            root,
            &["update-index", "--cacheinfo", &state.staged_mode, hash],
            &[&entry.path],
        )
        .map_err(|_| FAILED)?;
        Ok(())
    }
}

fn range(field: &str, sign: char) -> Result<(usize, usize)> {
    let span = field.strip_prefix(sign).ok_or(UNSUPPORTED)?;
    let (line, count) = span.split_once(',').unwrap_or((span, "1"));
    let line = line.parse::<usize>().map_err(|_| UNSUPPORTED)?;
    let count = count.parse::<usize>().map_err(|_| UNSUPPORTED)?;
    // Empty spans refer to the line before the insertion.
    let start = line
        .checked_sub(usize::from(count > 0))
        .ok_or(UNSUPPORTED)?;
    Ok((start, count))
}

fn splice(index: &[u8], hunk: &str, reverse: bool) -> Result<Vec<u8>> {
    let mut lines = hunk.split_inclusive('\n');
    let header = lines.next().ok_or(UNSUPPORTED)?;
    let mut fields = header.split_ascii_whitespace();
    if fields.next() != Some("@@") {
        return Err(UNSUPPORTED);
    }
    let old = range(fields.next().ok_or(UNSUPPORTED)?, '-')?;
    let new = range(fields.next().ok_or(UNSUPPORTED)?, '+')?;
    if fields.next() != Some("@@") {
        return Err(UNSUPPORTED);
    }
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut counts = (0, 0);
    let mut lines = lines.peekable();
    while let Some(line) = lines.next() {
        let (&kind, mut bytes) = line.as_bytes().split_first().ok_or(UNSUPPORTED)?;
        if !matches!(kind, b' ' | b'-' | b'+') {
            return Err(UNSUPPORTED);
        }
        if lines
            .next_if_eq(&"\\ No newline at end of file\n")
            .is_some()
        {
            bytes = bytes.strip_suffix(b"\n").ok_or(UNSUPPORTED)?;
        }
        if kind != b'+' {
            left.extend_from_slice(bytes);
            counts.0 += 1;
        }
        if kind != b'-' {
            right.extend_from_slice(bytes);
            counts.1 += 1;
        }
    }
    if counts != (old.1, new.1) || left == right {
        return Err(UNSUPPORTED);
    }
    let (start, before, after) = if reverse {
        (new.0, right, left)
    } else {
        (old.0, left, right)
    };
    let offset = if start == 0 {
        0
    } else {
        index
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .nth(start - 1)
            .ok_or(STALE)?
            .0
            + 1
    };
    let rest = index[offset..]
        .strip_prefix(before.as_slice())
        .ok_or(STALE)?;
    Ok([&index[..offset], after.as_slice(), rest].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_lines_repeated_context_and_unequal_offsets() {
        let diff = "@@ -2 +7 @@\n-owl\n+finch\n";
        assert_eq!(
            splice(b"owl\nowl\nowl\n", diff, false).unwrap(),
            b"owl\nfinch\nowl\n"
        );
        assert_eq!(splice(b"finch\nfinch\n", diff, true), Err(STALE));
        assert_eq!(splice(b"owl\nx\nowl\n", diff, false), Err(STALE));
    }
    #[test]
    fn eof_and_empty_spans() {
        let diff = "@@ -0,0 +1 @@\n+owl\n\\ No newline at end of file\n";
        assert_eq!(splice(b"", diff, false).unwrap(), b"owl");
        assert_eq!(splice(b"owl", diff, true).unwrap(), b"");
        let diff = "@@ -1,2 +1,2 @@\n finch\r\n-owl\n\\ No newline at end of file\n+heron\r\n";
        assert_eq!(
            splice(b"finch\r\nowl", diff, false).unwrap(),
            b"finch\r\nheron\r\n"
        );
    }
}
