//! The repository's own settings file: `nit.toml` at its root, or `.nit/config.toml`. It says what
//! the repository's files are (generated, tests, docs) in the same words as config.toml, and holds
//! your per-repository commands and AI choices. A file git tracks may set file categories only:
//! everything that runs code or sends it somewhere is ignored, so a pull request can't run a
//! command or switch accounts on the reviewer's machine.

use std::path::{Path, PathBuf};

use serde::Deserialize;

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
    write_atomic(file, &doc.to_string())
}

/// Writes through a temporary file and renames it, so a reader never sees half of it.
fn write_atomic(file: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = file.with_extension(format!("toml.{}.tmp", std::process::id()));
    let out = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, file));
    if let Err(e) = out {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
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
