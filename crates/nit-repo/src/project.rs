//! The repository's own settings file: `nit.toml` at its root, or `.nit/config.toml`. It says what
//! the repository's files are (generated, tests, docs) in the same words as config.toml, and holds
//! your per-repository commands and AI choices. A file git tracks may set file categories only:
//! everything that runs code or sends it somewhere is ignored, so a pull request can't run a
//! command or switch accounts on the reviewer's machine.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use nit_app::conf::file::{line_of, line_of_key, write_whole, Problem};
use nit_app::conf::settings::Files;
use nit_app::term;

/// `.nit/config.toml`, the file Settings creates when a repository has neither name.
pub const FILE: &str = ".nit/config.toml";
/// `nit.toml` at the repository's root: the same file by another name.
pub const ROOT_FILE: &str = "nit.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Project {
    /// Patterns for what a file is. Your own patterns win over these; these win over
    /// .gitattributes and nit's conventions.
    pub files: Files,
}

/// The repository's file, found: its path, its name for messages, and the checkout it is in (the
/// review's, or the main one it fell back to).
#[derive(Debug)]
pub struct RepoFile {
    pub path: PathBuf,
    pub name: &'static str,
    pub root: PathBuf,
}

/// Whether both names exist in `root`.
fn both(root: &Path) -> bool {
    root.join(FILE).is_file() && root.join(ROOT_FILE).is_file()
}

/// The repository's file in `root` alone: whichever of the two names exists, or the file Settings
/// creates when neither does. `None` when both exist, which nit refuses to read (the warning names
/// them). Used where the checkout itself is what matters, never a fallback to another worktree.
#[must_use]
pub fn repo_file(root: &Path) -> Option<PathBuf> {
    let in_nit = root.join(FILE);
    let at_root = root.join(ROOT_FILE);
    match (in_nit.is_file(), at_root.is_file()) {
        (true, true) => {
            term::warn(&format!(
                "ignoring both {ROOT_FILE} and {FILE} in {}: remove one",
                term::tilde(root)
            ));
            None
        }
        (false, true) => Some(at_root),
        // Neither, or only `.nit/config.toml`: the file Settings writes.
        _ => Some(in_nit),
    }
}

/// The file to read: whichever of the two names exists in `root`, else the main checkout's when
/// `root` is a linked worktree without one. `None` when both names exist somewhere nit looks, or
/// no file exists anywhere.
pub async fn find(root: &Path) -> Option<RepoFile> {
    let in_nit = root.join(FILE).is_file();
    let at_root = root.join(ROOT_FILE).is_file();
    if in_nit && at_root {
        term::warn(&format!(
            "ignoring both {ROOT_FILE} and {FILE} in {}: remove one",
            term::tilde(root)
        ));
        return None;
    }
    if in_nit {
        return Some(RepoFile {
            path: root.join(FILE),
            name: FILE,
            root: root.to_path_buf(),
        });
    }
    if at_root {
        return Some(RepoFile {
            path: root.join(ROOT_FILE),
            name: ROOT_FILE,
            root: root.to_path_buf(),
        });
    }
    // Neither here: a linked worktree reads the main checkout's.
    let main = crate::git::main_root(root).await?;
    if main == root {
        return None;
    }
    let in_nit = main.join(FILE).is_file();
    let at_root = main.join(ROOT_FILE).is_file();
    if in_nit && at_root {
        term::warn(&format!(
            "ignoring both {ROOT_FILE} and {FILE} in {}: remove one",
            term::tilde(&main)
        ));
        return None;
    }
    if in_nit {
        Some(RepoFile {
            path: main.join(FILE),
            name: FILE,
            root: main,
        })
    } else if at_root {
        Some(RepoFile {
            path: main.join(ROOT_FILE),
            name: ROOT_FILE,
            root: main,
        })
    } else {
        None
    }
}

/// Whether git tracks the repository's file. A tracked file may not run commands or choose where
/// code goes, so `[commands]` and the AI and language-server choices in it are ignored.
pub async fn tracked(root: &Path) -> bool {
    let Some(found) = find(root).await else {
        return false;
    };
    crate::git::tracked(&found.root, found.name)
}

/// The repository's own settings; none when it has no file, or one that isn't TOML.
#[must_use]
pub async fn read(root: &Path) -> Project {
    find(root)
        .await
        .and_then(|found| std::fs::read_to_string(&found.path).ok())
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The repository's file as Settings shows it: where it is, whether git tracks it, and what is
/// wrong with it, each with what to do about it.
#[derive(Debug, Default, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct RepoFileState {
    /// Its path, as it is typed; `None` when there is none, or nit reads neither of two.
    pub file: Option<String>,
    pub tracked: bool,
    pub problems: Vec<Problem>,
}

/// Names an older nit read, which this one doesn't.
const OLD: [&str; 2] = [".nit.toml", ".nit.local.toml"];
/// Says in the log that an old file in `root` is no longer read.
pub(crate) fn warn_of_old(root: &Path) {
    for old in OLD
        .map(|name| root.join(name))
        .iter()
        .filter(|f| f.is_file())
    {
        term::warn(&format!(
            "nit no longer reads {}: move its settings to {ROOT_FILE} or {FILE}",
            term::tilde(old)
        ));
    }
}

/// The patterns `[files]` holds.
const FILES: [&str; 3] = ["generated", "tests", "docs"];

/// [`RepoFileState`] for the checkout at `root`.
pub async fn state(root: &Path) -> RepoFileState {
    let found = find(root).await;
    let mut dirs = vec![root.to_path_buf()];
    // Compared resolved: git gives the real path, and `root` can reach it through a link.
    let here = root.canonicalize().ok();
    dirs.extend(
        crate::git::main_root(root)
            .await
            .filter(|m| m.canonicalize().ok() != here),
    );
    let whole = |message| Problem {
        key: String::new(),
        line: None,
        message,
    };
    let mut state = RepoFileState::default();
    if found.is_none() {
        if let Some(dir) = dirs.iter().find(|d| both(d)) {
            state.problems.push(whole(format!(
                "{ROOT_FILE} and {FILE} both exist in {}, so nit reads neither. Remove one.",
                term::tilde(dir)
            )));
        }
    }
    let target = found.as_ref().map_or(FILE, |f| f.name);
    for old in dirs.iter().flat_map(|d| OLD.map(|name| d.join(name))) {
        if old.is_file() {
            state.problems.push(whole(format!(
                "nit no longer reads {}. Move its settings to {target}, then delete it.",
                term::tilde(&old)
            )));
        }
    }
    if let Some(found) = found {
        state.file = Some(term::tilde(&found.path));
        state.tracked = crate::git::tracked(&found.root, found.name);
        match std::fs::read_to_string(&found.path) {
            Ok(text) => state
                .problems
                .extend(problems_in(&text, found.name, state.tracked)),
            Err(e) => state.problems.push(whole(format!("It can't be read: {e}"))),
        }
    }
    state
}

/// What is wrong in the text of the repository's file `name`.
fn problems_in(text: &str, name: &str, tracked: bool) -> Vec<Problem> {
    let table = match toml::from_str::<Project>(text).and_then(|_| toml::from_str(text)) {
        Ok(toml::Value::Table(table)) => table,
        Ok(_) => return Vec::new(),
        Err(e) => {
            return vec![Problem {
                key: String::new(),
                line: e.span().map(|s| line_of(text, s.start)),
                message: format!(
                    "{}. Until it is fixed, nit uses nothing in {name}.",
                    e.message()
                ),
            }]
        }
    };
    let mut problems = Vec::new();
    let mut wrong = |path: &[&str], message: String| {
        problems.push(Problem {
            key: path.join("."),
            line: line_of_key(text, path),
            message,
        });
    };
    for (key, value) in &table {
        match key.as_str() {
            "files" => {
                for name in value.as_table().into_iter().flat_map(toml::Table::keys) {
                    if !FILES.contains(&name.as_str()) {
                        wrong(
                            &["files", name],
                            format!("nit has no such setting. Use {}.", FILES.join(", ")),
                        );
                    }
                }
            }
            "commands" if tracked => wrong(
                &["commands"],
                format!("Ignored, because {name} is committed and could run a command on a reviewer's machine. To use it, run git rm --cached {name}."),
            ),
            "commands" => {
                let commands = value.as_table();
                if commands.is_none() {
                    wrong(&["commands"], "It isn't a table: write [commands].".into());
                }
                for (name, run) in commands.into_iter().flatten() {
                    if !crate::config::COMMANDS.contains(&name.as_str()) {
                        wrong(
                            &["commands", name],
                            format!(
                                "nit has no such command. Use {}.",
                                crate::config::COMMANDS.join(" or ")
                            ),
                        );
                    } else if run.as_str().is_none_or(|r| r.trim().is_empty()) {
                        wrong(
                            &["commands", name],
                            "Write the command as text in quotes.".into(),
                        );
                    }
                }
            }
            other => wrong(
                &[other],
                "nit doesn't read this here, only [files] and [commands]. Put it in config.toml, under [repo.\"…\"].".into(),
            ),
        }
    }
    problems
}

/// Adds `path` to the repository's generated files, keeping whatever else the file says.
///
/// # Errors
/// With what to tell the reader, when both names exist, the file can't be read as TOML or written.
pub async fn add_generated(root: &Path, path: &str) -> Result<(), String> {
    if let Some(found) = find(root).await {
        return add_to(&found.path, path);
    }
    // No file anywhere, or both names somewhere. Refuse the conflict; else create in the main
    // checkout, so a linked worktree and the main one share it.
    if both(root) {
        return Err(format!(
            "both {ROOT_FILE} and {FILE} exist here: remove one, then try again"
        ));
    }
    let main = crate::git::main_root(root)
        .await
        .unwrap_or_else(|| root.to_path_buf());
    if main != root && both(&main) {
        return Err(format!(
            "both {ROOT_FILE} and {FILE} exist in the main checkout: remove one, then try again"
        ));
    }
    add_to(&main.join(FILE), path)
}

fn add_to(file: &Path, path: &str) -> Result<(), String> {
    // One at a time: two read together would each write back the file without the other's.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{FILE} isn't TOML: {e}"))?;
    let not = |what: &str| format!("{FILE}: {what} isn't what nit expects there");
    let files = doc.entry("files").or_insert(toml_edit::table());
    let files = files.as_table_mut().ok_or_else(|| not("files"))?;
    let list = files
        .entry("generated")
        .or_insert(toml_edit::value(toml_edit::Array::new()));
    let list = list.as_array_mut().ok_or_else(|| not("files.generated"))?;
    // The path itself, not a pattern: `[` or `*` in a file's name must not match others.
    let pattern = globset::escape(path);
    if !list.iter().any(|v| v.as_str() == Some(&pattern)) {
        list.push(pattern);
    }
    write_whole(file, &doc.to_string()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::categories::categorize;
    use nit_app::types::FileCategory;

    #[tokio::test]
    async fn a_repository_says_which_of_its_files_are_generated() {
        let dir = crate::git::tests::repo();
        let root = dir.path();
        let paths = [
            "api+/[id]/schema.json".to_owned(),
            "api+/x/schema.json".to_owned(),
        ];
        assert!(categorize(root, &paths, &Files::default()).await.is_empty());

        // Added twice is there once, beside what the file already said.
        std::fs::create_dir(root.join(".nit")).unwrap();
        std::fs::write(root.join(FILE), "# ours\n[files]\ntests = [\"e2e/**\"]\n").unwrap();
        add_generated(root, &paths[0]).await.unwrap();
        add_generated(root, &paths[0]).await.unwrap();
        let text = std::fs::read_to_string(root.join(FILE)).unwrap();
        assert!(text.starts_with("# ours\n"), "{text}");
        assert_eq!(read(root).await.files.tests, ["e2e/**"]);
        assert_eq!(read(root).await.files.generated.len(), 1);

        // Only that file, though its name has what a pattern would read as a set.
        let kinds = categorize(root, &paths, &Files::default()).await;
        assert_eq!(kinds.get(&paths[0]), Some(&FileCategory::Generated));
        assert_eq!(kinds.get(&paths[1]), None);
    }

    #[tokio::test]
    async fn nit_toml_at_the_root_is_read_and_both_names_mean_neither() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(ROOT_FILE), "[files]\ngenerated = [\"out/**\"]\n").unwrap();
        assert_eq!(read(root).await.files.generated, ["out/**"]);

        // Both names: neither is read, so no generated files apply, and a write is refused.
        std::fs::create_dir_all(root.join(".nit")).unwrap();
        std::fs::write(root.join(FILE), "[files]\ngenerated = [\"in-nit/**\"]\n").unwrap();
        assert_eq!(read(root).await.files.generated, Vec::<String>::new());
        assert!(add_generated(root, "x.ts").await.is_err());
    }

    #[test]
    fn two_writes_at_once_both_stay() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::thread::scope(|s| {
            for n in 0..8 {
                let file = &file;
                s.spawn(move || add_to(file, &format!("out/{n}.ts")).unwrap());
            }
        });
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            (0..8).all(|n| text.contains(&format!("out/{n}.ts"))),
            "{text}"
        );
        // Nothing of the writes is left beside it.
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[tokio::test]
    async fn what_is_wrong_with_the_file_is_said_with_its_line_and_what_to_do() {
        use crate::git::tests::git;
        let dir = crate::git::tests::repo();
        let root = dir.path();
        let said = |s: &RepoFileState| {
            s.problems
                .iter()
                .map(|p| (p.key.clone(), p.line))
                .collect::<Vec<_>>()
        };
        let none = state(root).await;
        assert!(none.file.is_none() && none.problems.is_empty(), "{none:?}");

        // The old names are said, with the file to move them to.
        std::fs::write(root.join(".nit.toml"), "").unwrap();
        std::fs::write(root.join(".nit.local.toml"), "").unwrap();
        let old = state(root).await;
        assert_eq!(old.problems.len(), 2, "{old:?}");
        assert!(old.problems[0].message.contains(".nit/config.toml"));
        std::fs::remove_file(root.join(".nit.toml")).unwrap();
        std::fs::remove_file(root.join(".nit.local.toml")).unwrap();

        let file = root.join(ROOT_FILE);
        let good = "[files]\ntests = [\"e2e/**\"]\n[commands]\neditor = \"zed\"\n";
        std::fs::write(&file, good).unwrap();
        let clean = state(root).await;
        assert!(!clean.tracked && clean.problems.is_empty(), "{clean:?}");
        assert!(clean.file.unwrap().ends_with("nit.toml"));

        let wrong = "[files]\ntest = []\n[commands]\neditor = 1\nlint = \"x\"\n[ai]\nreviewer = \"codex\"\n";
        std::fs::write(&file, wrong).unwrap();
        let mut found = said(&state(root).await);
        found.sort();
        assert_eq!(
            found,
            [
                ("ai".to_owned(), Some(6)),
                ("commands.editor".to_owned(), Some(4)),
                ("commands.lint".to_owned(), Some(5)),
                ("files.test".to_owned(), Some(2)),
            ]
        );
        std::fs::write(&file, "[files]\n\ntests = \"e2e\"\n").unwrap();
        assert_eq!(said(&state(root).await), [(String::new(), Some(3))]);

        // Committed: its commands are ignored, and it says how to use them.
        std::fs::write(&file, good).unwrap();
        git(root, &["add", ROOT_FILE]);
        let committed = state(root).await;
        assert!(committed.tracked);
        assert_eq!(said(&committed), [("commands".to_owned(), Some(3))]);
        assert!(committed.problems[0]
            .message
            .contains("git rm --cached nit.toml"));
    }

    #[tokio::test]
    async fn a_linked_worktree_reads_the_main_checkouts_file() {
        use crate::git::tests::git;
        let main = tempfile::tempdir().unwrap();
        git(main.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(main.path().join("a"), "x\n").unwrap();
        git(main.path(), &["add", "."]);
        git(main.path(), &["commit", "-q", "-m", "init"]);
        // The main checkout's own, untracked file.
        std::fs::write(
            main.path().join(ROOT_FILE),
            "[files]\ngenerated = [\"out/**\"]\n",
        )
        .unwrap();

        let wt = tempfile::tempdir().unwrap();
        let linked = wt.path().join("w");
        git(
            main.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "other",
                linked.to_str().unwrap(),
            ],
        );
        assert!(
            crate::git::main_root(&linked).await.is_some(),
            "the worktree needs a git common dir"
        );
        let found = find(&linked).await.unwrap();
        assert_eq!(
            found.path,
            main.path().canonicalize().unwrap().join(ROOT_FILE)
        );
        assert_eq!(found.name, ROOT_FILE);
        assert_eq!(
            read(&linked).await.files.generated,
            ["out/**"],
            "a worktree with no file reads the main checkout's"
        );
    }
}
