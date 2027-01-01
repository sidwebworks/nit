//! How much a change asks of its reviewer: an effort level from the lines a person has to read,
//! and the risks beside it. Measured, never guessed: the same change rates the same, and every
//! reason is a fact the page can open.
//!
//! The lines to read are the changed lines less what needs no reading: generated files and lock
//! files, hunks that only reformat, blocks that only moved, and the copy a migration makes of a
//! SQL function it restates. Tests and docs are read faster than code, so they weigh less. Risks
//! are never folded into the level: a two-line change can break thirty callers, and a 900-line
//! new page can break none.

use std::collections::HashMap;

use nit_app::types::{FileCategory, Side};
use serde::{Deserialize, Serialize};

/// Lines of code a careful reviewer reads in an hour. Studies of review put the pace that still
/// finds defects at 200 to 400; past it, reviewers miss more.
const LINES_AN_HOUR: u32 = 400;
/// Tests and docs read this many times faster than code.
const TEST_PACE: u32 = 3;
const DOCS_PACE: u32 = 5;
/// Minutes each area past the first adds: reading another part of the codebase means loading
/// its context first.
const AREA_MINUTES: u32 = 3;
/// The minutes each level starts at: Light, Medium, Heavy.
const LEVELS: [u32; 3] = [10, 30, 60];

/// One changed file as the rating counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLines {
    pub path: String,
    /// Generated, test or docs; a file that only reformats is [`FileCategory::Formatting`].
    pub category: Option<FileCategory>,
    /// Lines added and removed, as git counts them.
    pub lines: u32,
    /// Of those, the lines that need no reading: reformatting, moved blocks, a restated copy.
    pub reformatted: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "RatingLevel")
)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Quick,
    Light,
    Medium,
    Heavy,
}

/// Something the change can break, with the place to look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "RatingRisk")
)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Risk {
    /// A declaration whose shape changed, or that was removed, still used outside the change:
    /// the one with the most uses, and how many others there are.
    #[serde(rename_all = "camelCase")]
    Callers {
        name: String,
        path: String,
        line: u32,
        removed: bool,
        uses: usize,
        others: usize,
    },
    /// A migration dated before the base's newest: it runs out of order, or never.
    #[serde(rename_all = "camelCase")]
    Backdated { path: String, newest: String },
    /// What a co-review found and nit checked, still waiting for the reviewer: the first
    /// finding's opening sentence and its lines, and how many there are.
    #[serde(rename_all = "camelCase")]
    Found {
        said: String,
        path: String,
        line: u32,
        side: Side,
        count: usize,
    },
}

/// What one changed file holds of the risks, so the file list can mark it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileRisk {
    pub path: String,
    /// Places outside the change that its changed or removed declarations reach.
    pub uses: usize,
    /// A migration dated before the base's newest.
    pub backdated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Rating {
    pub level: Level,
    /// About how long a careful read takes.
    pub minutes: u32,
    /// Lines of code to read, and the files they are in.
    pub read: u32,
    pub files: usize,
    /// Every changed line, as git counts them.
    pub total: u32,
    /// What is set aside or weighs less: lines in tests, docs, reformatted or moved code, and
    /// generated files.
    pub tests: u32,
    pub docs: u32,
    pub reformatted: u32,
    pub generated: u32,
    /// The parts of the codebase the code to read is in, the most lines first.
    pub areas: Vec<String>,
    pub risks: Vec<Risk>,
    /// Each file the risks are in, in the change's order. [`rate`] leaves it empty: the caller
    /// that read the uses fills it. No default, so a rating kept from before it
    /// existed is worked out again.
    pub at_risk: Vec<FileRisk>,
}

/// Folders that only hold other parts (`apps/shop`, `crates/nit-code`): an area is the first
/// folder below them.
const CONTAINERS: [&str; 14] = [
    "apps", "packages", "crates", "libs", "lib", "src", "app", "modules", "services", "internal",
    "pkg", "cmd", "source", "projects",
];

/// The part of the codebase a path is in: its first folder that isn't only a container, or
/// the repository's root for a file at the top.
#[must_use]
pub fn area(path: &str) -> String {
    let mut folders: Vec<&str> = path.split('/').collect();
    folders.pop();
    folders
        .iter()
        .find(|f| !CONTAINERS.contains(f))
        .or(folders.last())
        .map_or_else(|| "root".to_owned(), |f| (*f).to_owned())
}

/// The rating of a change: its files' lines and the risks found in it.
#[must_use]
pub fn rate(files: &[FileLines], risks: Vec<Risk>) -> Rating {
    let (mut read, mut tests, mut docs, mut reformatted, mut generated, mut total) =
        (0, 0, 0, 0, 0, 0);
    let mut code_files = 0;
    let mut by_area: HashMap<String, u32> = HashMap::new();
    for f in files {
        total += f.lines;
        let needed = f.lines.saturating_sub(f.reformatted);
        match f.category {
            Some(FileCategory::Generated) => generated += f.lines,
            Some(FileCategory::Formatting) => reformatted += f.lines,
            Some(FileCategory::Test) => {
                tests += needed;
                reformatted += f.lines - needed;
            }
            Some(FileCategory::Docs) => {
                docs += needed;
                reformatted += f.lines - needed;
            }
            None => {
                read += needed;
                reformatted += f.lines - needed;
                if needed > 0 {
                    code_files += 1;
                    *by_area.entry(area(&f.path)).or_default() += needed;
                }
            }
        }
    }
    let mut areas: Vec<(String, u32)> = by_area.into_iter().collect();
    areas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let weighed = read + tests / TEST_PACE + docs / DOCS_PACE;
    let switching = AREA_MINUTES * u32::try_from(areas.len().saturating_sub(1)).unwrap_or(u32::MAX);
    let reading = (weighed * 60).div_ceil(LINES_AN_HOUR);
    let minutes = match (reading + switching, total) {
        (0, 0) => 0,
        (0, _) => 1,
        (m, _) => m,
    };
    let level = match LEVELS.iter().filter(|&&from| minutes >= from).count() {
        0 => Level::Quick,
        1 => Level::Light,
        2 => Level::Medium,
        _ => Level::Heavy,
    };
    Rating {
        level,
        minutes,
        read,
        files: code_files,
        total,
        tests,
        docs,
        reformatted,
        generated,
        areas: areas.into_iter().map(|(a, _)| a).collect(),
        risks,
        at_risk: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, category: Option<FileCategory>, lines: u32, reformatted: u32) -> FileLines {
        FileLines {
            path: path.to_owned(),
            category,
            lines,
            reformatted,
        }
    }

    #[test]
    fn an_area_is_the_first_folder_that_is_not_only_a_container() {
        assert_eq!(area("apps/shop/app/modules/invoicing/a.ts"), "shop");
        assert_eq!(area("crates/nit-code/src/rating.rs"), "nit-code");
        assert_eq!(area("web/review/Code.tsx"), "web");
        assert_eq!(
            area("src/lib.rs"),
            "src",
            "a container with nothing below it"
        );
        assert_eq!(area("README.md"), "root");
    }

    #[test]
    fn generated_files_and_reformatting_are_set_aside_from_the_lines_to_read() {
        let r = rate(
            &[
                file("pnpm-lock.yaml", Some(FileCategory::Generated), 4_800, 0),
                file("src/a.ts", None, 12, 10),
                file("src/b.ts", Some(FileCategory::Formatting), 40, 0),
            ],
            vec![],
        );
        assert_eq!(
            (r.read, r.generated, r.reformatted, r.total),
            (2, 4_800, 50, 4_852)
        );
        assert_eq!((r.level, r.minutes, r.files), (Level::Quick, 1, 1));
    }

    #[test]
    fn tests_and_docs_weigh_less_than_code() {
        let code = rate(&[file("api/a.ts", None, 400, 0)], vec![]);
        let tests = rate(
            &[file("api/a.test.ts", Some(FileCategory::Test), 400, 0)],
            vec![],
        );
        let docs = rate(
            &[file("docs/a.md", Some(FileCategory::Docs), 400, 0)],
            vec![],
        );
        assert_eq!((code.minutes, tests.minutes, docs.minutes), (60, 20, 12));
        assert_eq!(
            (code.level, tests.level, docs.level),
            (Level::Heavy, Level::Light, Level::Light)
        );
        assert_eq!(tests.read, 0, "tests aren't code to read");
    }

    #[test]
    fn each_area_past_the_first_adds_minutes() {
        let one = rate(
            &[file("api/a.ts", None, 40, 0), file("api/b.ts", None, 40, 0)],
            vec![],
        );
        let three = rate(
            &[
                file("api/a.ts", None, 40, 0),
                file("web/b.ts", None, 30, 0),
                file("db/c.sql", None, 10, 0),
            ],
            vec![],
        );
        assert_eq!(one.minutes, 12);
        assert_eq!(three.minutes, 12 + 2 * AREA_MINUTES);
        assert_eq!(three.areas, ["api", "web", "db"], "most lines first");
    }

    #[test]
    fn the_levels_start_at_ten_thirty_and_sixty_minutes() {
        let at = |lines| rate(&[file("a/b.ts", None, lines, 0)], vec![]).level;
        assert_eq!(at(60), Level::Quick); // 9 minutes
        assert_eq!(at(67), Level::Light); // 10.05
        assert_eq!(at(200), Level::Medium); // 30
        assert_eq!(at(399), Level::Heavy); // 59.85, rounded up
    }

    #[test]
    fn an_empty_change_takes_no_time_and_any_change_at_least_a_minute() {
        assert_eq!(rate(&[], vec![]).minutes, 0);
        let lock = rate(
            &[file("Cargo.lock", Some(FileCategory::Generated), 30, 0)],
            vec![],
        );
        assert_eq!((lock.minutes, lock.level), (1, Level::Quick));
    }

    #[test]
    fn risks_are_kept_beside_the_level_not_folded_into_it() {
        let risk = Risk::Backdated {
            path: "db/20260101_a.sql".into(),
            newest: "20260301_b.sql".into(),
        };
        let r = rate(&[file("a/b.ts", None, 2, 0)], vec![risk.clone()]);
        assert_eq!((r.level, r.risks), (Level::Quick, vec![risk]));
    }

    #[test]
    fn the_page_reads_it_in_camel_case_with_each_risk_by_its_kind() {
        let r = rate(
            &[],
            vec![Risk::Callers {
                name: "pay".into(),
                path: "a.ts".into(),
                line: 3,
                removed: false,
                uses: 6,
                others: 1,
            }],
        );
        let v = serde_json::to_value(&r).unwrap_or_default();
        assert_eq!(v["level"], "quick");
        assert_eq!(v["risks"][0]["kind"], "callers");
        assert_eq!(v["risks"][0]["uses"], 6);
        assert!(v.get("reformatted").is_some());
    }
}
