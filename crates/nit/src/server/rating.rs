//! The review's rating (`nit-code`, `rating.rs`): how much the change asks of its reviewer, from
//! what nit already reads of it, and what a co-review found there. Kept per review with the patch
//! it rates, so the Launchpad lists each review's last rating without reading its diff again.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Value};

use super::api::ApiError;
use super::ops::NoInput;
use super::state::{AppState, Shared};
use nit_app::types::{Draft, FileCategory, Severity, Verdict};
use nit_code::patch::{self, changed_paths, FileDiff, Kind, Part};
use nit_code::rating::{rate, FileLines, FileRisk, Rating, Risk};
use nit_code::tokendiff::Noise;
use nit_repo::git;

/// The most files compared by syntax for blocks that only moved: each is two parses. Past it,
/// a file's lines all count as lines to read.
const MOST_COMPARED: usize = 300;

/// Where a review keeps its last rating: `{rev, measured, rating}`, the patch it rated, what nit
/// measured of it, and that with what a co-review found.
#[must_use]
pub fn rating_key(review: &str) -> String {
    format!("rating:{review}")
}

/// The rating as the Launchpad shows it: the last one kept for a review, whatever its patch.
#[must_use]
pub fn kept(store: &nit_app::store::Store, review: &str) -> Option<Rating> {
    serde_json::from_value(store.setting(&rating_key(review))["rating"].clone()).ok()
}

/// `change.rating`.
pub(super) async fn rating(s: Shared, _: NoInput) -> Result<Rating, ApiError> {
    Ok(rated(&s).await)
}

/// The review's rating now: what nit measured, with what a co-review found that the reviewer
/// hasn't dismissed. Proposals change without the patch, so they are read each time. What was
/// measured is kept while the patch, the commit it is against, the base's tip and nit are the
/// same: the code searched for callers and tests is then the same too.
pub async fn rated(s: &AppState) -> Rating {
    // One at a time: the page and the warm-up on opening ask together.
    let _one = s.rating.lock().await;
    // Kept by the files' fingerprint: a rating kept for them needs no patch written.
    let (files, tip) = tokio::join!(
        s.files(false),
        git::out(&s.root, ["rev-parse", s.base.as_str()])
    );
    let of = json!([files.rev(), &*s.merge_base(), tip, crate::this_nit::VERSION]);
    let key = rating_key(&s.review);
    let saved = s.store.setting(&key);
    let measured = match serde_json::from_value::<Rating>(saved["measured"].clone()) {
        Ok(kept) if saved["of"] == of => kept,
        _ => work_out(s, &files.whole().await).await,
    };
    let mut rating = measured.clone();
    rating
        .risks
        .extend(found(&s.store.drafts().unwrap_or_default()));
    let now = json!({ "of": of, "measured": measured, "rating": rating });
    if now != saved {
        let _ = s.store.set_setting(&key, &now);
    }
    rating
}

/// What a co-review found that counts as a risk: proposals about what the code does (not how it
/// is built), important, confirmed by reading the evidence, and not dismissed.
fn found(drafts: &[Draft]) -> Option<Risk> {
    let counting: Vec<&Draft> = drafts
        .iter()
        .filter(|d| {
            d.proposal.as_ref().is_some_and(|p| {
                p.verdict == Verdict::Confirmed
                    && p.severity == Severity::Important
                    && p.kind.is_none()
                    && !p.dismissed
            })
        })
        .collect();
    let first = counting.first()?;
    Some(Risk::Found {
        said: opening(&first.body),
        path: first.path.clone(),
        line: first.end,
        side: first.side,
        count: counting.len(),
    })
}

/// A finding's first sentence, without the backticks its Markdown wraps code in.
fn opening(body: &str) -> String {
    let line = body.trim().lines().next().unwrap_or_default();
    let end = line.find(". ").map_or(line.len(), |i| i + 1);
    line[..end].replace('`', "")
}

/// Lines added and removed in a hunk.
fn hunk_lines(hunk: &patch::Hunk) -> u32 {
    hunk.parts
        .iter()
        .map(|p| match p {
            Part::Change(c) => c.additions + c.deletions,
            Part::Context(_) => 0,
        })
        .sum()
}

/// Lines of a migration that only copy the SQL functions it restates: each restated
/// definition's lines less those that differ from the definition it replaces.
fn restated_copy(restated: &Value) -> u32 {
    restated.as_array().map_or(0, |all| {
        all.iter()
            .filter(|r| !r["earlier"].is_null())
            .map(|r| {
                let span = r["end"].as_u64().unwrap_or(0) + 1 - r["line"].as_u64().unwrap_or(1);
                let differ = r["diff"]
                    .as_str()
                    .unwrap_or_default()
                    .lines()
                    .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
                    .count() as u64
                    + r["cut"].as_u64().unwrap_or(0);
                u32::try_from(span.saturating_sub(differ)).unwrap_or(0)
            })
            .sum()
    })
}

/// Whether a file has a run of lines both removed and added: without one, nothing in it moved.
fn changes_both_sides(f: &FileDiff) -> bool {
    f.hunks
        .iter()
        .flat_map(|h| &h.parts)
        .any(|p| matches!(p, Part::Change(c) if c.additions > 0 && c.deletions > 0))
}

/// Each file's lines, and of them those that need no reading.
async fn lines_of(
    s: &AppState,
    text: &str,
    files: &[FileDiff],
    categories: &BTreeMap<String, FileCategory>,
) -> Vec<FileLines> {
    let is_generated =
        |f: &FileDiff| categories.get(&f.name).copied() == Some(FileCategory::Generated);
    let compared: Vec<&str> = files
        .iter()
        .filter(|f| f.kind == Kind::Change && !is_generated(f) && changes_both_sides(f))
        .take(MOST_COMPARED)
        .map(|f| f.name.as_str())
        .collect();
    let moved: HashMap<&str, u32> = compared
        .iter()
        .copied()
        .zip(s.nav.moved_lines(&compared, text).await)
        .collect();
    let noise = s.nav.noise_hunks(text, &Noise::ALL).await;
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let lines: u32 = f.hunks.iter().map(hunk_lines).sum();
        let mut reformatted = 0;
        if !is_generated(f) {
            if let Some(hunks) = noise.get(&f.name) {
                reformatted += hunks
                    .iter()
                    .filter_map(|&h| f.hunks.get(h))
                    .map(hunk_lines)
                    .sum::<u32>();
            }
            reformatted += moved.get(f.name.as_str()).copied().unwrap_or(0);
            if f.name.to_ascii_lowercase().ends_with(".sql") {
                reformatted += restated_copy(&s.nav.restated(&f.name, text).await);
            }
        }
        out.push(FileLines {
            path: f.name.clone(),
            category: categories.get(&f.name).copied(),
            lines,
            reformatted: reformatted.min(lines),
        });
    }
    out
}

/// The declarations whose changed shape or removal reaches places outside the change, with how
/// many, the most first. A name another declaration shares is left out: its uses are both's,
/// and a common one (`new`, `load`) would count half the repository.
fn reaching<'a>(
    impact: &'a Value,
    categories: &BTreeMap<String, FileCategory>,
) -> Vec<(&'a Value, usize)> {
    let reach = |d: &Value| -> usize {
        // Listed places mean its uses are what it breaks; else what reads a changed value.
        let places = d["places"].as_array().is_some_and(|p| !p.is_empty());
        let read: u64 = d["readers"]
            .as_array()
            .map_or(0, |r| r.iter().filter_map(|x| x["uses"].as_u64()).sum());
        if places {
            usize::try_from(d["uses"].as_u64().unwrap_or(0)).unwrap_or(0)
        } else {
            usize::try_from(read).unwrap_or(0)
        }
    };
    let mut reaching: Vec<(&Value, usize)> = impact["symbols"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| {
            d["path"]
                .as_str()
                .is_some_and(|p| !categories.contains_key(p))
        })
        .filter(|d| d["ambiguous"] != true)
        .map(|d| (d, reach(d)))
        .filter(|(_, n)| *n > 0)
        .collect();
    reaching.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    reaching
}

/// The declaration that reaches the most places outside the change, and how many others do.
fn callers(reaching: &[(&Value, usize)]) -> Option<Risk> {
    let (top, uses) = reaching.first()?;
    Some(Risk::Callers {
        name: top["name"].as_str()?.to_owned(),
        path: top["path"].as_str()?.to_owned(),
        line: u32::try_from(top["line"].as_u64().unwrap_or(1)).unwrap_or(1),
        removed: top["removed"] == true,
        uses: *uses,
        others: reaching.len() - 1,
    })
}

/// Each changed file the risks are in, in the change's order: the places its declarations
/// reach, how many of them no test uses, and whether it is a backdated migration.
fn at_risk(
    paths: &[&str],
    reaching: &[(&Value, usize)],
    untested: &[&str],
    backdated: &[&str],
) -> Vec<FileRisk> {
    paths
        .iter()
        .map(|&path| FileRisk {
            path: path.to_owned(),
            uses: reaching
                .iter()
                .filter(|(d, _)| d["path"] == path)
                .map(|(_, n)| n)
                .sum(),
            untested: untested.iter().filter(|p| **p == path).count(),
            backdated: backdated.contains(&path),
        })
        .filter(|r| r.uses > 0 || r.untested > 0 || r.backdated)
        .collect()
}

async fn work_out(s: &AppState, text: &str) -> Rating {
    // The navigator's reading of the patch, shared: the impact below reads the same one.
    let files = s.nav.diff_files(text).await;
    let paths = changed_paths(text);
    let categories = super::review::categorized(&s.root, &paths).await;
    let added: Vec<String> = files
        .iter()
        .filter(|f| f.kind == Kind::New)
        .map(|f| f.name.clone())
        .collect();
    let (lines, impact, backdated) = tokio::join!(
        lines_of(s, text, &files, &categories),
        s.nav.impact(text),
        git::backdated(&s.root, &s.base, &added),
    );
    let mut risks = Vec::new();
    let reaching = reaching(&impact, &categories);
    risks.extend(callers(&reaching));
    for (path, newest) in &backdated {
        let newest = newest.rsplit('/').next().unwrap_or(newest).to_owned();
        risks.push(Risk::Backdated {
            path: path.clone(),
            newest,
        });
    }
    let untested: Vec<_> = super::agent::tested(s, text, &categories)
        .await
        .into_iter()
        .filter(|t| t.in_change.is_empty() && t.elsewhere.is_empty())
        .collect();
    if let Some(first) = untested.first() {
        risks.push(Risk::Untested {
            name: first.name.clone(),
            path: first.path.clone(),
            line: first.line,
            count: untested.len(),
        });
    }
    let untested_paths: Vec<&str> = untested.iter().map(|t| t.path.as_str()).collect();
    let backdated: Vec<&str> = backdated.iter().map(|(p, _)| p.as_str()).collect();
    Rating {
        at_risk: at_risk(
            &files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            &reaching,
            &untested_paths,
            &backdated,
        ),
        ..rate(&lines, risks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_app::types::FindingKind;

    fn proposal(id: &str, kind: Option<FindingKind>, severity: Severity, dismissed: bool) -> Draft {
        let at = nit_app::types::Place {
            path: "src/pay.ts".into(),
            side: nit_app::types::Side::Additions,
            start: 4,
            end: 5,
        };
        let proposal = nit_app::types::Proposal {
            kind,
            dismissed,
            ..nit_app::types::Proposal::new(Verdict::Confirmed, severity)
        };
        let body = "`total` drops the cents. Round once, at the end.";
        Draft {
            id: id.into(),
            ..Draft::proposed(at, Vec::new(), body.into(), proposal)
        }
    }

    #[test]
    fn a_co_reviews_important_behaviour_findings_are_a_risk_and_the_rest_are_not() {
        let drafts = [
            proposal(
                "a",
                Some(FindingKind::Structure),
                Severity::Important,
                false,
            ),
            proposal("b", None, Severity::Nit, false),
            proposal("c", None, Severity::Important, true),
            proposal("d", None, Severity::Important, false),
            proposal("e", None, Severity::Important, false),
        ];
        assert_eq!(
            found(&drafts),
            Some(Risk::Found {
                said: "total drops the cents.".into(),
                path: "src/pay.ts".into(),
                line: 5,
                side: nit_app::types::Side::Additions,
                count: 2,
            })
        );
        assert_eq!(found(&drafts[..3]), None);
    }

    #[test]
    fn a_restated_function_counts_only_its_difference_and_a_new_one_counts_whole() {
        let restated = json!([
            {"name": "f", "line": 1, "end": 100, "earlier": {"path": "a.sql", "line": 1}, "diff": "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n", "cut": 0},
            {"name": "g", "line": 101, "end": 140, "earlier": null, "diff": "", "cut": 0},
        ]);
        assert_eq!(restated_copy(&restated), 99);
    }

    #[test]
    fn the_callers_risk_is_the_declaration_that_reaches_most_and_skips_body_changes_shared_names_and_tests(
    ) {
        let impact = json!({"symbols": [
            {"name": "inner", "path": "a.ts", "line": 2, "uses": 40, "places": [], "readers": []},
            {"name": "new", "path": "a.rs", "line": 5, "uses": 376, "places": [{}], "readers": [], "ambiguous": true},
            {"name": "pay", "path": "a.ts", "line": 9, "uses": 6, "places": [{}], "readers": []},
            {"name": "fail", "path": "b.ts", "line": 3, "uses": 9, "places": [], "readers": [{"uses": 2}]},
            {"name": "helper", "path": "a.test.ts", "line": 1, "uses": 50, "places": [{}], "readers": []},
        ]});
        let categories = BTreeMap::from([("a.test.ts".to_owned(), FileCategory::Test)]);
        assert_eq!(
            callers(&reaching(&impact, &categories)),
            Some(Risk::Callers {
                name: "pay".into(),
                path: "a.ts".into(),
                line: 9,
                removed: false,
                uses: 6,
                others: 1,
            })
        );
        let none = json!({"symbols": []});
        assert_eq!(callers(&reaching(&none, &categories)), None);
    }

    #[test]
    fn each_file_the_risks_are_in_says_what_it_reaches_what_is_untested_and_if_it_is_backdated() {
        let impact = json!({"symbols": [
            {"name": "pay", "path": "a.ts", "line": 9, "uses": 6, "places": [{}], "readers": []},
            {"name": "refund", "path": "a.ts", "line": 20, "uses": 2, "places": [{}], "readers": []},
        ]});
        let reaching = reaching(&impact, &BTreeMap::new());
        let risky = at_risk(
            &["a.ts", "b.ts", "c.sql", "d.ts"],
            &reaching,
            &["b.ts", "a.ts", "b.ts"],
            &["c.sql"],
        );
        let summary: Vec<_> = risky
            .iter()
            .map(|r| (r.path.as_str(), r.uses, r.untested, r.backdated))
            .collect();
        assert_eq!(
            summary,
            [
                ("a.ts", 8, 1, false),
                ("b.ts", 0, 2, false),
                ("c.sql", 0, 0, true)
            ]
        );
    }
}
