//! The search of the lines a change removed: the one part of the base a search of the folder
//! can't find, because they are no longer on disk.

use serde::Deserialize;

use super::api::ApiError;
use super::state::Shared;

/// A line of the base the change removed: its file there, and its line there.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "RemovedMatch"))]
pub(super) struct Removed {
    path: String,
    line: u32,
    text: String,
    ranges: Vec<[usize; 2]>,
}

/// What a search looks for in the lines the change removed, read as the search of the folder reads
/// it: capitals make it exact, and a pattern that is not a valid expression is plain text.
fn matcher(text: &str, regex: bool, case_sensitive: bool) -> Option<regex::Regex> {
    let exact = case_sensitive || text.chars().any(char::is_uppercase);
    let build = |pattern: &str| {
        regex::RegexBuilder::new(pattern)
            .case_insensitive(!exact)
            .build()
            .ok()
    };
    regex
        .then(|| build(text))
        .flatten()
        .or_else(|| build(&regex::escape(text)))
}

/// Where `wanted` is in `line`, in UTF-16 units, as the page counts.
fn ranges(line: &str, wanted: &regex::Regex) -> Vec<[usize; 2]> {
    let units = |to: usize| line[..to].encode_utf16().count();
    wanted
        .find_iter(line)
        .filter(|m| !m.is_empty())
        .map(|m| [units(m.start()), units(m.end())])
        .collect()
}

/// The lines of `patch` the change removes that `wanted` is in, at most `limit`. The search reads
/// the folder as it is on disk, so these are the one part of the base it can't find: everything
/// else the base had at the branch's start is still on disk.
fn removed_lines(patch: &str, wanted: &regex::Regex, limit: usize) -> Vec<Removed> {
    let (mut file, mut old, mut found) = (None::<&str>, 0u32, Vec::new());
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            file = None;
        } else if let Some(name) = line.strip_prefix("--- ") {
            // A new file's old side is /dev/null: it removes nothing.
            file = name.strip_prefix("a/");
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            old = hunk
                .split([',', ' '])
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        } else if old == 0 {
            // Before a file's first hunk: its header lines.
        } else if let Some(gone) = line.strip_prefix('-') {
            let text: String = gone.chars().take(400).collect();
            let ranges = ranges(&text, wanted);
            if let Some(path) = file.filter(|_| !ranges.is_empty()) {
                found.push(Removed {
                    path: path.to_owned(),
                    line: old,
                    text,
                    ranges,
                });
                if found.len() == limit {
                    break;
                }
            }
            old += 1;
        } else if line.starts_with(' ') {
            old += 1;
        }
    }
    found
}

/// `search.removed`: text or an expression, with capitals exact or with `case` always.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RemovedInput {
    pub q: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub regex: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub case: Option<bool>,
}

/// `search.removed`: the lines the change removed from the base that hold the text: what a search
/// of the folder can't find, because they are no longer in it. None for a query under 3 bytes or
/// over 500.
pub(super) async fn search_removed(
    s: Shared,
    input: RemovedInput,
) -> Result<Vec<Removed>, ApiError> {
    let text = input.q.trim();
    if text.len() < 3 || text.len() > 500 {
        return Ok(Vec::new());
    }
    let regex = input.regex.unwrap_or(false);
    let Some(wanted) = matcher(text, regex, input.case.unwrap_or(false)) else {
        return Ok(Vec::new());
    };
    let patch = s.patch(false).await;
    Ok(removed_lines(&patch, &wanted, 200))
}

#[cfg(test)]
mod removed_tests {
    use super::*;

    #[test]
    fn the_lines_a_change_removed_are_found_by_their_text_at_their_old_line() {
        let patch = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -10,4 +10,3 @@ fn x() {\n keep\n-let oldName = 1;\n-other\n+let newName = 1;\n keep\n\
diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+oldName here is added, not removed\n\
diff --git a/b.rs b/c.rs\nsimilarity index 90%\nrename from b.rs\nrename to c.rs\n--- a/b.rs\n+++ b/c.rs\n@@ -3 +3 @@\n-use OLDNAME;\n+use x;\n";
        let find =
            |text: &str, limit| removed_lines(patch, &matcher(text, false, false).unwrap(), limit);
        let at = |found: &[Removed]| -> Vec<(String, u32)> {
            found.iter().map(|r| (r.path.clone(), r.line)).collect()
        };
        // No capitals: case doesn't count. A renamed file's line is at its old path.
        assert_eq!(
            at(&find("oldname", 20)),
            [("a.rs".to_owned(), 11), ("b.rs".to_owned(), 3)]
        );
        // Capitals make it exact, and an added line never counts.
        assert_eq!(at(&find("oldName", 20)), [("a.rs".to_owned(), 11)]);
        assert_eq!(find("oldname", 1).len(), 1);
        assert_eq!(find("newName", 20), []);
        // A header line that starts with - is not a removed line.
        assert_eq!(find("a/a.rs", 20), []);
        // The search's own choices: the case as typed, and an expression.
        let with = |text: &str, regex, case| {
            at(&removed_lines(
                patch,
                &matcher(text, regex, case).unwrap(),
                20,
            ))
        };
        assert_eq!(with("oldname", false, true), []);
        assert_eq!(with("^use old", true, false), [("b.rs".to_owned(), 3)]);
        assert_eq!(with("oldName =(", true, false), []);
        assert_eq!(find("oldName", 20)[0].ranges, [[4, 11]]);
    }
}
