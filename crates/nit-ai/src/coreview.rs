//! Co-review: its prompts and schema, a large change split into parts, and the checks on what
//! comes back.
//!
//! The prompt follows what the best reviewers converged on: only issues it's sure of, validated,
//! guidelines quoted, only what this pull request introduces, silence over noise. Then nit checks
//! every finding itself, because a model's own severity and confidence are unreliable: the anchor
//! text must match the file, the line must be in the diff, a cited rule must really say what it's
//! quoted as saying and apply to the file.

pub mod account;
pub mod findings;
pub mod prompt;

use std::collections::BTreeMap;
use std::path::Path;

use nit_app::types::{FileCategory, Lens};
use nit_code::patch::{hunk_ranges, FileDiffs};

use self::prompt::{angle_block, review_prompt, rules_block, Asked, ANGLES};
use crate::guidelines::Guidelines;
use crate::prompt::{list, utf16_len};

/// What one reviewer may propose: asked of it in its instructions (spelled out there). Nits are
/// held to `MAX_NITS` over the whole review too.
#[cfg(test)]
const MAX_FINDINGS: usize = 5;

const MAX_NITS: usize = 2;

/// The most findings a review of one part keeps over its reviewers' angles, most severe first.
const MAX_KEPT: usize = 10;

/// The largest patch (in characters) a prompt carries whole; a larger one is read file by file
/// with `file_diff`.
const REVIEW_INLINE: usize = 120_000;

/// The most of a pull request's description a co-review prompt carries (UTF-16 units).
const MOST_DESCRIPTION: usize = 12_000;

/// A change larger than [`REVIEW_INLINE`] is reviewed in parts, each its own session with its
/// part's diff whole in the prompt: at most this much of the patch, and this many files.
const PART_INLINE: usize = 80_000;

const PART_FILES: usize = 25;

/// The most findings a review in parts keeps, over all its parts.
const MAX_FINDINGS_IN_PARTS: usize = 20;

/// The most findings a review in `parts` parts keeps.
#[must_use]
pub fn most_findings(parts: usize) -> usize {
    (MAX_KEPT * parts).clamp(MAX_KEPT, MAX_FINDINGS_IN_PARTS)
}

/// What nit leaves out of a review in parts, and says so: generated files, docs and translation
/// catalogs. None for a file it reviews.
#[must_use]
pub fn set_aside(path: &str, categories: &BTreeMap<String, FileCategory>) -> Option<&'static str> {
    match categories.get(path) {
        Some(FileCategory::Generated) => Some("generated"),
        Some(FileCategory::Docs) => Some("docs"),
        _ if Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("po") || e.eq_ignore_ascii_case("pot")) =>
        {
            Some("translation catalogs")
        }
        _ => None,
    }
}

/// The files of the change as the parts a co-review reads, each part's diff whole in its prompt:
/// one part when the patch fits in one, else the files nit reviews ([`set_aside`]) by folder, so
/// what works together is read together.
#[must_use]
pub fn parts(patch: &str, categories: &BTreeMap<String, FileCategory>) -> Vec<Vec<String>> {
    fn folder(p: &str) -> &str {
        p.rsplit_once('/').map_or("", |(d, _)| d)
    }
    let files: Vec<String> = hunk_ranges(patch).into_iter().map(|(p, _)| p).collect();
    if utf16_len(patch) <= REVIEW_INLINE {
        return vec![files];
    }
    let mut kept: Vec<String> = files
        .iter()
        .filter(|f| set_aside(f, categories).is_none())
        .cloned()
        .collect();
    if kept.is_empty() {
        return vec![files];
    }
    kept.sort_by(|a, b| folder(a).cmp(folder(b)).then_with(|| a.cmp(b)));
    let diffs = FileDiffs::new(patch);
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut size = 0;
    for f in kept {
        let n = utf16_len(diffs.of(&f));
        match out.last_mut() {
            Some(part) if size + n <= PART_INLINE && part.len() < PART_FILES => {
                part.push(f);
                size += n;
            }
            _ => {
                out.push(vec![f]);
                size = n;
            }
        }
    }
    out
}

/// The part of `patch` that changes `files`, in their order.
#[must_use]
pub fn part_patch(patch: &str, files: &[String]) -> String {
    let diffs = FileDiffs::new(patch);
    files.iter().map(|f| diffs.of(f)).collect()
}

/// What a part's reviewer is told of the others; nothing for a review in one part.
#[must_use]
pub fn part_block(i: usize, parts: &[Vec<String>]) -> String {
    let n = parts.len();
    if n < 2 {
        return String::new();
    }
    let others: Vec<String> = parts
        .iter()
        .enumerate()
        .filter(|(j, _)| *j != i)
        .flat_map(|(_, p)| p.iter().cloned())
        .collect();
    format!(
        "<part number=\"{}\" of=\"{n}\">\nThe change is too large for one reviewer, so it is reviewed in {n} parts at once, each by its own; this is part {}. Review the files in <diff>. Read the other parts' code where this part's calls it or is called by it, but report findings and covered files only for this part's files: the others report theirs. That holds for the items in <review> too: one about another part's file is that part's to check, so leave it out of your report, unchecked included.\nThe other parts' files:\n{}\n</part>",
        i + 1,
        i + 1,
        list(&others)
    )
}

/// Each reviewer's files and prompt, a part's next to each other: a general review gives each
/// part one reviewer per [`ANGLES`], a review with a focus one. A prompt has its place among
/// the parts, its angle, what nit's review found (`found`, a [`review_block`]), and its part's
/// diff. `reformatted` counts the reformatting hunks left out of a part's files.
#[must_use]
pub fn part_prompts(
    patch: &str,
    parts: &[Vec<String>],
    reformatted: &dyn Fn(&[String]) -> usize,
    found: &str,
    asked: &Asked<'_>,
    guidelines: &Guidelines,
) -> Vec<(Vec<String>, String)> {
    let rules = guidelines
        .inline
        .iter()
        .chain(&guidelines.indexed)
        .find(|g| g.path == "REVIEW.md")
        .map_or_default(|g| crate::history::rules_in(&g.text));
    let angles: Vec<String> = if asked.lens == Lens::General {
        let n = ANGLES.len() + usize::from(!rules.is_empty());
        let mut angles: Vec<String> = (0..ANGLES.len()).map(|i| angle_block(i, n)).collect();
        if !rules.is_empty() {
            angles.push(rules_block(&rules, n));
        }
        angles
    } else {
        vec![String::new()]
    };
    let mut out = Vec::new();
    for (i, files) in parts.iter().enumerate() {
        let part = if parts.len() == 1 {
            patch.to_owned()
        } else {
            part_patch(patch, files)
        };
        let prompt = review_prompt(&part, reformatted(files), asked, guidelines);
        for angle in &angles {
            let text = [
                part_block(i, parts),
                angle.clone(),
                found.to_owned(),
                prompt.clone(),
            ]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
            out.push((files.clone(), text));
        }
    }
    out
}

/// How many parts the reviewers of [`part_prompts`] read: a part's reviewers are next to each
/// other, and no two parts have the same files.
#[must_use]
pub fn part_count(reviewers: &[Vec<String>]) -> usize {
    reviewers.chunk_by(|a, b| a == b).count()
}

#[cfg(test)]
mod tests;
