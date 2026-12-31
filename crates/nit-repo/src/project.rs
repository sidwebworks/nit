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

/// The repository's file: whichever of the two names exists. Both present means neither is read
/// (the warning names them). Neither present means [`FILE`], the one Settings creates.
#[must_use]
pub fn repo_file(root: &Path) -> Option<PathBuf> {
    let in_nit = root.join(FILE);
    let at_root = root.join(ROOT_FILE);
    match (in_nit.exists(), at_root.exists()) {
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

/// The name of the repository's file, for messages: [`FILE`] or [`ROOT_FILE`].
#[must_use]
pub fn name(root: &Path) -> &'static str {
    if root.join(ROOT_FILE).exists() && !root.join(FILE).exists() {
        ROOT_FILE
    } else {
        FILE
    }
}

/// Whether git tracks the repository's file. A tracked file may not run commands or choose where
/// code goes, so `[commands]` and the AI and language-server choices in it are ignored.
#[must_use]
pub fn tracked(root: &Path) -> bool {
    crate::git::tracked(root, name(root))
}

/// The repository's own settings; none when it has no file, or one that isn't TOML.
#[must_use]
pub fn read(root: &Path) -> Project {
    repo_file(root)
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// Adds `path` to the repository's generated files, keeping whatever else the file says.
///
/// # Errors
/// With what to tell the reader, when both names exist, the file can't be read as TOML or written.
pub fn add_generated(root: &Path, path: &str) -> Result<(), String> {
    let file = repo_file(root).ok_or_else(|| {
        format!("both {ROOT_FILE} and {FILE} exist here: remove one, then try again")
    })?;
    let text = std::fs::read_to_string(&file).unwrap_or_default();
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
    write_atomic(&file, &doc.to_string())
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
        add_generated(root, &paths[0]).unwrap();
        add_generated(root, &paths[0]).unwrap();
        let text = std::fs::read_to_string(root.join(FILE)).unwrap();
        assert!(text.starts_with("# ours\n"), "{text}");
        assert_eq!(read(root).files.tests, ["e2e/**"]);
        assert_eq!(read(root).files.generated.len(), 1);

        // Only that file, though its name has what a pattern would read as a set.
        let kinds = categorize(root, &paths, &Files::default()).await;
        assert_eq!(kinds.get(&paths[0]), Some(&FileCategory::Generated));
        assert_eq!(kinds.get(&paths[1]), None);
    }

    #[test]
    fn nit_toml_at_the_root_is_read_too_and_both_names_mean_neither() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(ROOT_FILE), "[files]\ngenerated = [\"out/**\"]\n").unwrap();
        assert_eq!(read(root).files.generated, ["out/**"]);
        assert_eq!(name(root), ROOT_FILE);

        // Both names: neither is read, so no generated files apply.
        std::fs::create_dir_all(root.join(".nit")).unwrap();
        std::fs::write(root.join(FILE), "[files]\ngenerated = [\"in-nit/**\"]\n").unwrap();
        assert_eq!(read(root).files.generated, Vec::<String>::new());
        assert!(add_generated(root, "x.ts").is_err());
    }
}
