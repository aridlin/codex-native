use crate::patch;
use std::{collections::HashMap, fmt::Write, ops::Range};

const CONTEXT: usize = 3;
const MAX_INPUT_LINES: usize = 100_000;
const MAX_PAIRS: usize = 512_000;
const TOO_LARGE: &str = "The Canvas comparison exceeds the 2 MiB diff limit.";

#[derive(Debug, PartialEq)]
struct Edit {
    old: Range<usize>,
    new: Range<usize>,
}

impl Edit {
    fn trim(&mut self, a: &[&str], b: &[&str]) {
        while !self.old.is_empty() && !self.new.is_empty() && a[self.old.start] == b[self.new.start]
        {
            self.old.start += 1;
            self.new.start += 1;
        }
        while !self.old.is_empty()
            && !self.new.is_empty()
            && a[self.old.end - 1] == b[self.new.end - 1]
        {
            self.old.end -= 1;
            self.new.end -= 1;
        }
    }
    fn changed(&self) -> bool {
        !self.old.is_empty() || !self.new.is_empty()
    }
}

// Longest common subsequence using a longest increasing subsequence of
// matching line positions. Processing matches in reverse keeps each line
// on the left from being paired twice. Extremely repetitive documents fall
// back to nearby matches for common lines and keep rare lines as anchors.
fn edits(a: &[&str], b: &[&str]) -> (Vec<Edit>, bool) {
    let mut region = Edit {
        old: 0..a.len(),
        new: 0..b.len(),
    };
    region.trim(a, b);
    if !region.changed() {
        return (Vec::new(), false);
    }
    let mut positions = HashMap::<&str, Vec<usize>>::new();
    for j in region.new.clone() {
        positions.entry(b[j]).or_default().push(j);
    }
    let pairs = a[region.old.clone()].iter().fold(0usize, |n, line| {
        n.saturating_add(positions.get(line).map_or(0, Vec::len))
    });
    let coarse = pairs > MAX_PAIRS;
    let mut links = Vec::new();
    let mut tails: Vec<(usize, usize)> = Vec::new();
    for i in region.old.clone() {
        let Some(matches) = positions.get(a[i]) else {
            continue;
        };
        let matches = if coarse && matches.len() > 5 {
            let near = matches.partition_point(|&col| col < i);
            let first = near.saturating_sub(2).min(matches.len() - 5);
            &matches[first..first + 5]
        } else {
            &matches[..]
        };
        for &j in matches.iter().rev() {
            let at = tails.partition_point(|&(col, _)| col < j);
            if tails.get(at).is_some_and(|&(col, _)| col == j) {
                continue;
            }
            let previous = at.checked_sub(1).map(|p| tails[p].1);
            let tail = (j, links.len());
            links.push((i, j, previous));
            if at == tails.len() {
                tails.push(tail);
            } else {
                tails[at] = tail;
            }
        }
    }
    let mut result = Vec::new();
    let mut at = tails.last().map(|t| t.1);
    while let Some(k) = at {
        let (i, j, previous) = links[k];
        let mut gap = Edit {
            old: i + 1..region.old.end,
            new: j + 1..region.new.end,
        };
        gap.trim(a, b);
        if gap.changed() {
            result.push(gap);
        }
        region.old.end = i;
        region.new.end = j;
        at = previous;
    }
    region.trim(a, b);
    if region.changed() {
        result.push(region);
    }
    result.reverse();
    (result, coarse)
}

fn span(range: Range<usize>) -> String {
    let n = range.len();
    match n {
        0 => format!("{},0", range.start),
        1 => (range.start + 1).to_string(),
        _ => format!("{},{n}", range.start + 1),
    }
}

fn emit(out: &mut String, sign: char, lines: &[&str]) {
    for line in lines {
        out.push(sign);
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    }
}

fn unified(name: &str, a: &[&str], b: &[&str], edits: &[Edit]) -> Result<String, &'static str> {
    let name = name.replace(char::is_control, "_");
    let mut out = format!("--- a/{name}\n+++ b/{name}\n");
    let mut i = 0;
    while i < edits.len() {
        let first = &edits[i];
        let lead = first.old.start.min(CONTEXT);
        let mut next = i + 1;
        while next < edits.len() && edits[next].old.start - edits[next - 1].old.end <= 2 * CONTEXT {
            next += 1;
        }
        let last = &edits[next - 1];
        let trail = (a.len() - last.old.end).min(CONTEXT);
        let old = first.old.start - lead..last.old.end + trail;
        let new = first.new.start - lead..last.new.end + trail;
        writeln!(out, "@@ -{} +{} @@", span(old.clone()), span(new)).unwrap();
        let mut pos = old.start;
        for edit in &edits[i..next] {
            emit(&mut out, ' ', &a[pos..edit.old.start]);
            emit(&mut out, '-', &a[edit.old.clone()]);
            emit(&mut out, '+', &b[edit.new.clone()]);
            pos = edit.old.end;
        }
        emit(&mut out, ' ', &a[pos..old.end]);
        if out.len() > patch::MAX_BYTES {
            return Err(TOO_LARGE);
        }
        i = next;
    }
    Ok(out)
}

pub(super) fn review(
    name: &str,
    before: &str,
    after: &str,
) -> Result<(patch::Review, bool), &'static str> {
    let split = |text| {
        str::split_inclusive(text, '\n')
            .take(MAX_INPUT_LINES + 1)
            .collect::<Vec<_>>()
    };
    let a = split(before);
    let b = split(after);
    if a.len().max(b.len()) > MAX_INPUT_LINES {
        return Err("Compare up to 100,000 lines per version.");
    }
    let (edits, coarse) = edits(&a, &b);
    if edits.is_empty() {
        return Err("No changes to review.");
    }
    let patch = unified(name, &a, &b, &edits)?;
    Ok((patch::Review::parse(patch)?, coarse))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(before: &str, after: &str) -> String {
        let a: Vec<_> = before.split_inclusive('\n').collect();
        let b: Vec<_> = after.split_inclusive('\n').collect();
        unified("sample", &a, &b, &edits(&a, &b).0).unwrap()
    }

    #[test]
    fn exact_endings_empty_documents_and_inert_name() {
        assert_eq!(
            diff("", "Łódź"),
            "--- a/sample\n+++ b/sample\n@@ -0,0 +1 @@\n+Łódź\n\\ No newline at end of file\n"
        );
        assert_eq!(
            diff("first\r\nlast\n", ""),
            "--- a/sample\n+++ b/sample\n@@ -1,2 +0,0 @@\n-first\r\n-last\n"
        );
        assert_eq!(
            diff("last", "last\n"),
            "--- a/sample\n+++ b/sample\n@@ -1 +1 @@\n-last\n\\ No newline at end of file\n+last\n"
        );
        let (doc, _) = review("a\n--- q\n+++ z", "-- x\n", "++ y\n").unwrap();
        assert_eq!(doc.summary(), "1 file  ·  +1  −1");
        assert!(review("a", "same", "same").is_err());
    }

    #[test]
    fn context_hunks_have_independent_numbering_after_insertions() {
        assert_eq!(
            diff("a\nb\nc\nd\ne\nf\ng\nh\ni\n", "x\nz\nb\nc\nd\ne\nf\ng\nh\n"),
            "--- a/sample\n+++ b/sample\n@@ -1,4 +1,5 @@\n-a\n+x\n+z\n b\n c\n d\n@@ -6,4 +7,3 @@\n f\n g\n h\n-i\n"
        );
        assert_eq!(
            diff("a\nb\nc\nd\ne\nf\ng\nh\n", "x\nb\nc\nd\ne\nf\ng\n")
                .matches("@@ -")
                .count(),
            1
        );
    }

    #[test]
    fn non_overlapping_ranges_reconstruct_repeated_lines() {
        fn word(n: usize) -> Vec<&'static str> {
            (0..n.ilog2())
                .map(|i| if (n >> i) & 1 == 1 { "x\n" } else { "y\n" })
                .collect()
        }
        for left in 1..64 {
            for right in 1..64 {
                let (a, b) = (word(left), word(right));
                let (changes, coarse) = edits(&a, &b);
                assert!(!coarse);
                let mut merged = a.clone();
                for edit in changes.iter().rev() {
                    merged.splice(edit.old.clone(), b[edit.new.clone()].iter().copied());
                }
                assert_eq!(merged, b);
            }
        }
    }

    #[test]
    fn dense_documents_stay_bounded_and_keep_common_edges() {
        let before = format!("head\nalpha\n{}beta\ntail\n", "repeat\n".repeat(1800));
        let after = before.replace("alpha", "red").replace("beta", "blue");
        let (doc, coarse) = review("a.txt", &before, &after).unwrap();
        assert!(coarse);
        assert_eq!(doc.summary(), "1 file  ·  +2  −2");
        assert!(review("a", "", &"x\n".repeat(MAX_INPUT_LINES + 1)).is_err());
        assert!(review("a", "", &"Ł".repeat(super::super::super::OPEN_LIMIT)).is_err());
    }
}
