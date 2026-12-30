//! Plugin checks: filtering changed files to the checks that asked for them, and the file
//! primitives a check callback reads through. Filtering happens in Rust before a plugin sees a
//! file, so Lua only runs on the files that match.

use globset::{GlobBuilder, GlobMatcher};
use regex::Regex;
use std::collections::HashMap;
use std::path::Path;

use crate::spec::Check;

/// One changed file handed to a plugin check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckInput {
    pub path: String,
    /// The file's new-side text.
    pub text: String,
    /// New-side line numbers the change touches, sorted; checks search only these lines unless
    /// they ask for the whole file.
    pub lines: Vec<u32>,
}

/// One finding a plugin check reports.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "testing", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CheckFinding {
    /// `<plugin>.<check>`.
    pub check: String,
    pub path: String,
    pub line: u32,
    pub message: String,
}

/// One hit a check's search found: a 1-based line number and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub line: u32,
    pub text: String,
}

/// A check's `paths`: globs with `/`, file names without one.
pub(crate) struct Paths(Vec<(GlobMatcher, bool)>);

impl Paths {
    pub(crate) fn new(patterns: &[String]) -> Self {
        let mut out = vec![];
        for pattern in patterns {
            if let Ok(glob) = GlobBuilder::new(pattern)
                .literal_separator(true)
                .backslash_escape(false)
                .build()
            {
                out.push((glob.compile_matcher(), !pattern.contains('/')));
            }
        }
        Self(out)
    }

    pub(crate) fn matches(&self, path: &str) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|(glob, basename)| {
                if *basename {
                    Path::new(path)
                        .file_name()
                        .is_some_and(|name| glob.is_match(name))
                } else {
                    glob.is_match(path)
                }
            })
    }
}

/// Whether `path` is one of `languages`: an extension or a common language name.
pub(crate) fn language_matches(languages: &[String], path: &str) -> bool {
    if languages.is_empty() {
        return true;
    }
    let Some(ext) = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return false;
    };
    languages.iter().any(|language| {
        let language = language.trim_start_matches('.').to_ascii_lowercase();
        extensions(&language).is_some_and(|list| list.contains(&ext.as_str()))
    })
}

fn extensions(language: &str) -> Option<&'static [&'static str]> {
    Some(match language {
        "rust" | "rs" => &["rs"],
        "lua" | "luau" => &["lua"],
        "typescript" | "ts" => &["ts", "tsx", "mts", "cts"],
        "javascript" | "js" => &["js", "jsx", "mjs", "cjs"],
        "go" | "golang" => &["go"],
        "python" | "py" => &["py", "pyi"],
        "ruby" | "rb" => &["rb", "rake"],
        "java" => &["java"],
        "kotlin" | "kt" => &["kt", "kts"],
        "swift" => &["swift"],
        "c" => &["c", "h"],
        "cpp" | "c++" | "cxx" => &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        "csharp" | "c#" => &["cs"],
        "php" => &["php"],
        "shell" | "bash" | "sh" => &["sh", "bash", "zsh"],
        "yaml" | "yml" => &["yaml", "yml"],
        "json" => &["json"],
        "toml" => &["toml"],
        "markdown" | "md" => &["md", "mdx"],
        "html" => &["html", "htm"],
        "css" => &["css", "scss", "sass", "less"],
        "sql" => &["sql"],
        "xml" => &["xml"],
        _ => return None,
    })
}

/// Indices into `files` of the files `check` asked for.
pub(crate) fn matching(check: &Check, files: &[CheckInput]) -> Vec<usize> {
    if files.is_empty() {
        return vec![];
    }
    let paths = Paths::new(&check.paths);
    files
        .iter()
        .enumerate()
        .filter(|(_, file)| {
            paths.matches(&file.path) && language_matches(&check.languages, &file.path)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Lines of a file as the checks see them, and the regular expressions they searched with so a
/// check calling `ctx:find` on each file compiles its pattern once.
pub(crate) struct FileText<'a> {
    pub text: &'a str,
    pub changed: &'a [u32],
}

impl FileText<'_> {
    /// Lines `pattern` matches, on the changed lines or the whole file.
    pub(crate) fn find(
        &self,
        pattern: &str,
        all: bool,
        limit: usize,
        cache: &mut HashMap<String, Regex>,
    ) -> Result<Vec<Hit>, String> {
        if !cache.contains_key(pattern) {
            let re = Regex::new(pattern).map_err(|e| format!("invalid pattern: {e}"))?;
            cache.insert(pattern.to_string(), re);
        }
        let Some(re) = cache.get(pattern) else {
            return Ok(vec![]);
        };
        let lines: Vec<&str> = self.text.lines().collect();
        let wanted: Vec<u32> = if all {
            (1..=u32::try_from(lines.len()).unwrap_or(u32::MAX)).collect()
        } else {
            self.changed.to_vec()
        };
        let mut hits = vec![];
        for line in wanted {
            if hits.len() >= limit {
                break;
            }
            let Ok(i) = usize::try_from(line.saturating_sub(1)) else {
                continue;
            };
            if let Some(text) = lines.get(i).filter(|text| re.is_match(text)) {
                hits.push(Hit {
                    line,
                    text: (*text).to_string(),
                });
            }
        }
        Ok(hits)
    }

    pub(crate) fn line(&self, line: u32) -> Option<&str> {
        let i = usize::try_from(line.checked_sub(1)?).ok()?;
        self.text.lines().nth(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(paths: &[&str], languages: &[&str]) -> Check {
        Check {
            id: "demo.one".into(),
            title: "One".into(),
            paths: paths.iter().map(|s| (*s).to_string()).collect(),
            languages: languages.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    fn file(path: &str) -> CheckInput {
        CheckInput {
            path: path.into(),
            text: String::new(),
            lines: vec![1],
        }
    }

    #[test]
    fn paths_and_languages_choose_the_files_once() {
        let files = [
            file("src/main.rs"),
            file("src/lib.rs"),
            file("src/readme.md"),
            file("tests/main.rs"),
            file("main.rs"),
        ];
        let picked = |c: Check| -> Vec<String> {
            matching(&c, &files)
                .into_iter()
                .map(|i| files[i].path.clone())
                .collect()
        };
        assert_eq!(
            picked(check(&["src/**"], &["rust"])),
            ["src/main.rs", "src/lib.rs"]
        );
        assert_eq!(
            picked(check(&["*.rs"], &[])),
            ["src/main.rs", "src/lib.rs", "tests/main.rs", "main.rs"]
        );
        assert_eq!(picked(check(&[], &["markdown"])), ["src/readme.md"]);
        assert_eq!(
            picked(check(&["src/*.rs"], &["rs"])),
            ["src/main.rs", "src/lib.rs"]
        );
        assert_eq!(picked(check(&["nope/**"], &[])).len(), 0);
    }

    #[test]
    fn find_reads_changed_lines_unless_the_whole_file_is_asked_for() {
        let text = "one TODO\ntwo\ntodo three\n";
        let file = FileText {
            text,
            changed: &[1, 2],
        };
        let mut cache = HashMap::new();
        let changed = file.find("TODO", false, 10, &mut cache).unwrap();
        assert_eq!(
            changed,
            [Hit {
                line: 1,
                text: "one TODO".into()
            }]
        );
        let whole = file.find("(?i)todo", true, 10, &mut cache).unwrap();
        assert_eq!(whole.len(), 2);
        assert_eq!(whole[1].line, 3);
        assert_eq!(file.line(2), Some("two"));
        assert_eq!(file.line(9), None);
        assert!(file.find("(", true, 10, &mut cache).is_err());
    }
}
