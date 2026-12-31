//! Installing, updating and removing plugins from Git repositories.
//!
//! A plugin from Git lives in `plugins/<name>` as a plain copy without `.git`. The lock file beside
//! the plugins folder records where it came from, the ref it tracks and the commit installed.

use crate::spec;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use tempfile::{Builder, NamedTempFile, TempDir};

const LOCK_FILE: &str = "plugins.lock.toml";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct LockFile {
    #[serde(default)]
    plugins: BTreeMap<String, Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Origin {
    Git {
        source: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
        #[serde(rename = "ref")]
        reference: String,
        commit: String,
    },
}

impl Origin {
    fn source_info(&self) -> SourceInfo {
        match self {
            Origin::Git {
                source,
                path,
                reference,
                commit,
            } => SourceInfo {
                source: source.clone(),
                path: (!path.is_empty()).then(|| path.clone()),
                reference: reference.clone(),
                commit: commit.clone(),
            },
        }
    }
}

/// What `nit plugin add` was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPlugin {
    pub url: String,
    pub path: Option<String>,
    pub reference: Option<String>,
}

/// Where an installed plugin came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    pub source: String,
    pub path: Option<String>,
    pub reference: String,
    pub commit: String,
}

/// A plugin as `nit plugin list` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSummary {
    pub name: String,
    pub version: String,
    pub description: String,
    pub error: Option<String>,
    pub source: Option<SourceInfo>,
}

/// A plugin that was just installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source: SourceInfo,
}

/// What one update changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Updated {
        name: String,
        version: String,
        from: String,
        to: String,
        reference: String,
    },
    Current {
        name: String,
        version: String,
        commit: String,
    },
}

/// Installs, updates and removes plugins under one plugins folder.
pub struct PluginManager {
    dir: PathBuf,
    lock: PathBuf,
}

impl PluginManager {
    /// Manages plugins in `dir`, with the lock file beside it.
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        let lock = dir
            .parent()
            .map_or_else(|| PathBuf::from(LOCK_FILE), |p| p.join(LOCK_FILE));
        Self { dir, lock }
    }

    /// The plugins folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The lock file beside it.
    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock
    }

    /// Installs `add` from Git, after checking its `plugin.lua`.
    ///
    /// # Errors
    /// When Git fails, the plugin can't be read, its name is already installed, or files can't
    /// be written.
    pub fn add(&self, add: &AddPlugin) -> Result<Installed, String> {
        let (url, reference) = split_ref(&add.url, add.reference.as_deref())?;
        let fetched = fetch(&url, reference.as_deref())?;
        let source_dir = plugin_dir(&fetched.repo(), add.path.as_deref())?;
        let spec = read_spec(&source_dir)?;
        let name = spec.name.clone();
        let target = self.dir.join(&name);
        if exists(&target) {
            return Err(format!(
                "plugin {name:?} is already installed; run nit plugin update {name}, or remove it first"
            ));
        }
        let staged = stage(&self.dir, &source_dir, &name, &spec)?;
        let origin = Origin::Git {
            source: url.clone(),
            path: add.path.clone().unwrap_or_default(),
            reference: fetched.reference.clone(),
            commit: fetched.commit.clone(),
        };
        let mut lock = self.read_lock()?;
        fs::rename(&staged.path, &target).map_err(|e| format!("couldn't install {name:?}: {e}"))?;
        lock.plugins.insert(name.clone(), origin);
        if let Err(e) = self.write_lock(&lock) {
            let _ = fs::remove_dir_all(&target);
            return Err(e);
        }
        let source = SourceInfo {
            source: url,
            path: add.path.clone().filter(|p| !p.is_empty()),
            reference: fetched.reference.clone(),
            commit: fetched.commit.clone(),
        };
        drop(fetched);
        Ok(Installed {
            name,
            version: spec.version,
            description: spec.description,
            source,
        })
    }

    /// Updates one managed plugin, or every managed plugin when `name` is `None`.
    ///
    /// # Errors
    /// When the plugin isn't managed, Git fails, the new source doesn't validate, or the folder
    /// can't be replaced. The old copy stays on validation or transfer failures.
    pub fn update(&self, name: Option<&str>) -> Result<Vec<Update>, String> {
        let lock = self.read_lock()?;
        let names: Vec<String> = match name {
            Some(name) => {
                if !lock.plugins.contains_key(name) {
                    return Err(format!(
                        "plugin {name:?} isn't managed by nit; it wasn't installed from Git"
                    ));
                }
                vec![name.to_string()]
            }
            None => lock.plugins.keys().cloned().collect(),
        };
        let mut outcomes = Vec::new();
        for name in names {
            outcomes.push(self.update_one(&lock, &name)?);
        }
        Ok(outcomes)
    }

    fn update_one(&self, lock: &LockFile, name: &str) -> Result<Update, String> {
        let Some(origin) = lock.plugins.get(name) else {
            return Err(format!("plugin {name:?} isn't managed by nit"));
        };
        let Origin::Git {
            source,
            path,
            reference,
            commit,
        } = origin;
        let fetched = fetch(source, Some(reference)).map_err(|e| format!("{name}: {e}"))?;
        let source_dir = plugin_dir(
            &fetched.repo(),
            Some(path.as_str()).filter(|p| !p.is_empty()),
        )
        .map_err(|e| format!("{name}: {e}"))?;
        let spec = read_spec(&source_dir).map_err(|e| format!("{name}: {e}"))?;
        if spec.name != name {
            return Err(format!(
                "{name}: its source now names the plugin {:?}; refusing to replace it",
                spec.name
            ));
        }
        if fetched.commit == *commit {
            return Ok(Update::Current {
                name: name.to_string(),
                version: spec.version,
                commit: fetched.commit,
            });
        }
        let staged =
            stage(&self.dir, &source_dir, name, &spec).map_err(|e| format!("{name}: {e}"))?;
        let target = self.dir.join(name);
        let backup = swap(&self.dir, &target, &staged.path).map_err(|e| format!("{name}: {e}"))?;
        let mut next = lock.clone();
        next.plugins.insert(
            name.to_string(),
            Origin::Git {
                source: source.clone(),
                path: path.clone(),
                reference: reference.clone(),
                commit: fetched.commit.clone(),
            },
        );
        if let Err(e) = self.write_lock(&next) {
            restore(&target, backup.as_ref());
            return Err(format!("{name}: {e}"));
        }
        drop(backup);
        let to = fetched.commit.clone();
        drop(fetched);
        Ok(Update::Updated {
            name: name.to_string(),
            version: spec.version,
            from: commit.clone(),
            to,
            reference: reference.clone(),
        })
    }

    /// Removes a plugin's folder and its lock entry.
    ///
    /// # Errors
    /// When the name isn't a plain plugin name, no plugin exists, or its files can't be removed.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        if !spec::plain_name(name) {
            return Err(format!("{name:?} isn't a plugin name"));
        }
        let path = self.dir.join(name);
        let mut lock = self.read_lock()?;
        let managed = lock.plugins.contains_key(name);
        let present = exists(&path);
        if !present && !managed {
            return Err(format!("there's no plugin named {name:?}"));
        }
        if present {
            remove_path(&path)?;
        }
        if managed {
            lock.plugins.remove(name);
            self.write_lock(&lock)?;
        }
        Ok(())
    }

    /// Every installed plugin, managed or local, with a broken source explained rather than hidden.
    ///
    /// # Errors
    /// When the lock file can't be read.
    pub fn list(&self) -> Result<Vec<PluginSummary>, String> {
        let lock = self.read_lock()?;
        let mut names: BTreeSet<String> = lock.plugins.keys().cloned().collect();
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if spec::plain_name(&name) && spec::has_entry(&entry.path()) {
                    names.insert(name);
                }
            }
        }
        let mut out = Vec::new();
        for name in names {
            let dir = self.dir.join(&name);
            let (version, description, error) = match spec::read_installed(&dir) {
                Ok(spec) => (spec.version, spec.description, None),
                Err(e) => (String::new(), String::new(), Some(e)),
            };
            let source = lock.plugins.get(&name).map(Origin::source_info);
            out.push(PluginSummary {
                name,
                version,
                description,
                error,
                source,
            });
        }
        Ok(out)
    }

    fn read_lock(&self) -> Result<LockFile, String> {
        let text = match fs::read_to_string(&self.lock) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LockFile::default()),
            Err(e) => return Err(format!("{} can't be read: {e}", self.lock.display())),
        };
        toml::from_str(&text).map_err(|e| format!("{} isn't valid: {e}", self.lock.display()))
    }

    fn write_lock(&self, lock: &LockFile) -> Result<(), String> {
        let parent = self.lock.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| format!("{} can't be made: {e}", parent.display()))?;
        let mut text = toml::to_string_pretty(lock)
            .map_err(|e| format!("couldn't write the plugin lock: {e}"))?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let mut temp = NamedTempFile::new_in(parent)
            .map_err(|e| format!("couldn't write the plugin lock: {e}"))?;
        temp.write_all(text.as_bytes())
            .map_err(|e| format!("couldn't write the plugin lock: {e}"))?;
        temp.persist(&self.lock)
            .map_err(|e| format!("couldn't write the plugin lock: {}", e.error))?;
        Ok(())
    }
}

struct Fetched {
    dir: TempDir,
    commit: String,
    reference: String,
}

impl Fetched {
    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }
}

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("couldn't run git: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("git {} failed with {}", args.join(" "), out.status)
    } else {
        err
    })
}

fn split_ref(url: &str, explicit: Option<&str>) -> Result<(String, Option<String>), String> {
    let (url, fragment) = match url.rsplit_once('#') {
        Some((url, reference)) if !reference.is_empty() => (url, Some(reference)),
        _ => (url, None),
    };
    match (fragment, explicit.map(str::trim).filter(|r| !r.is_empty())) {
        (Some(_), Some(_)) => Err("give the ref after # or with --ref, not both".into()),
        (Some(r), None) => Ok((url.to_string(), Some(r.to_string()))),
        (None, r) => Ok((url.to_string(), r.map(str::to_string))),
    }
}

fn is_commit(reference: &str) -> bool {
    reference.len() == 40 && reference.chars().all(|c| c.is_ascii_hexdigit())
}

fn fetch(url: &str, reference: Option<&str>) -> Result<Fetched, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("a plugin source needs a Git URL".into());
    }
    if url.starts_with('-') || url.chars().any(char::is_control) {
        return Err(format!("{url:?} isn't a Git URL"));
    }
    let reference = reference.map(str::trim).filter(|r| !r.is_empty());
    if let Some(r) = reference {
        if r.starts_with('-') || r.chars().any(char::is_whitespace) {
            return Err(format!("{r:?} isn't a Git ref"));
        }
    }
    let dir = Builder::new()
        .prefix("nit-plugin-")
        .tempdir()
        .map_err(|e| format!("couldn't make a temp folder: {e}"))?;
    let dest = dir.path().join("repo");
    let dest_text = dest
        .to_str()
        .ok_or_else(|| "the temp folder isn't UTF-8".to_string())?;
    if let Some(reference) = reference.filter(|r| is_commit(r)) {
        fs::create_dir_all(&dest).map_err(|e| format!("couldn't make a temp clone: {e}"))?;
        git(&["init", "--quiet", dest_text])?;
        git(&["-C", dest_text, "remote", "add", "origin", url])?;
        let shallow = git(&[
            "-C", dest_text, "fetch", "--quiet", "--depth", "1", "origin", reference,
        ]);
        if shallow.is_err() {
            git(&["-C", dest_text, "fetch", "--quiet", "origin"])?;
        }
        git(&[
            "-C", dest_text, "checkout", "--quiet", "--detach", reference,
        ])?;
    } else {
        let mut args = vec![
            "clone",
            "--quiet",
            "--depth",
            "1",
            "--no-recurse-submodules",
        ];
        if let Some(reference) = reference {
            args.extend(["--branch", reference, "--"]);
        } else {
            args.push("--");
        }
        args.push(url);
        args.push(dest_text);
        git(&args)?;
    }
    let commit = git(&["-C", dest_text, "rev-parse", "HEAD"])?;
    let tracked = if let Some(reference) = reference {
        reference.to_string()
    } else {
        let branch = git(&["-C", dest_text, "symbolic-ref", "--short", "HEAD"])
            .unwrap_or_else(|_| "HEAD".into());
        if branch.is_empty() {
            "HEAD".into()
        } else {
            branch
        }
    };
    Ok(Fetched {
        dir,
        commit,
        reference: tracked,
    })
}

fn plugin_dir(repo: &Path, path: Option<&str>) -> Result<PathBuf, String> {
    let Some(path) = path.map(str::trim).filter(|p| !p.is_empty()) else {
        return fs::canonicalize(repo).map_err(|e| format!("the repository can't be read: {e}"));
    };
    let rel = Path::new(path);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!("--path {path:?} must stay inside the repository"));
    }
    let root = fs::canonicalize(repo).map_err(|e| format!("the repository can't be read: {e}"))?;
    let found = fs::canonicalize(repo.join(rel))
        .map_err(|_| format!("the repository has no folder {path:?}"))?;
    if !found.starts_with(&root) {
        return Err(format!("--path {path:?} must stay inside the repository"));
    }
    Ok(found)
}

fn read_spec(dir: &Path) -> Result<spec::Spec, String> {
    let source = fs::read_to_string(dir.join("plugin.lua"))
        .map_err(|e| format!("plugin.lua can't be read: {e}"))?;
    let spec = spec::inspect(&source)?;
    if !spec.problems.is_empty() {
        return Err(spec.problems.join("; "));
    }
    Ok(spec)
}

struct Staged {
    _temp: TempDir,
    path: PathBuf,
}

fn stage(
    plugins: &Path,
    source: &Path,
    name: &str,
    expected: &spec::Spec,
) -> Result<Staged, String> {
    fs::create_dir_all(plugins).map_err(|e| format!("{} can't be made: {e}", plugins.display()))?;
    let temp = Builder::new()
        .prefix(".staging-")
        .tempdir_in(plugins)
        .map_err(|e| format!("couldn't make a staging folder: {e}"))?;
    let staged = temp.path().join(name);
    copy_tree(source, &staged)?;
    let checked = spec::read_installed(&staged)?;
    if checked.name != expected.name
        || checked.version != expected.version
        || checked.description != expected.description
    {
        return Err("the staged plugin doesn't match its source".into());
    }
    Ok(Staged {
        _temp: temp,
        path: staged,
    })
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{} can't be made: {e}", to.display()))?;
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(from)
        .map_err(|e| format!("{} can't be read: {e}", from.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{} can't be read: {e}", from.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let src = entry.path();
        let dst = to.join(&name);
        let kind = entry
            .file_type()
            .map_err(|e| format!("{} can't be read: {e}", src.display()))?;
        if kind.is_symlink() {
            return Err(format!(
                "{} is a symlink; plugins can't contain symlinks",
                src.strip_prefix(from).unwrap_or(&src).display()
            ));
        }
        if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else if kind.is_file() {
            fs::copy(&src, &dst).map_err(|e| {
                format!(
                    "{} can't be copied: {e}",
                    src.strip_prefix(from).unwrap_or(&src).display()
                )
            })?;
        }
    }
    Ok(())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| format!("{} can't be read: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        fs::remove_file(path).map_err(|e| format!("{} can't be removed: {e}", path.display()))
    } else {
        fs::remove_dir_all(path).map_err(|e| format!("{} can't be removed: {e}", path.display()))
    }
}

struct SwapBackup {
    _temp: TempDir,
    old: PathBuf,
}

fn swap(plugins: &Path, target: &Path, staged: &Path) -> Result<Option<SwapBackup>, String> {
    if !exists(target) {
        fs::rename(staged, target).map_err(|e| format!("couldn't replace the plugin: {e}"))?;
        return Ok(None);
    }
    let temp = Builder::new()
        .prefix(".backup-")
        .tempdir_in(plugins)
        .map_err(|e| format!("couldn't make a backup folder: {e}"))?;
    let old = temp.path().join("plugin");
    fs::rename(target, &old).map_err(|e| format!("couldn't move the old plugin aside: {e}"))?;
    if let Err(e) = fs::rename(staged, target) {
        let _ = fs::rename(&old, target);
        return Err(format!("couldn't replace the plugin: {e}"));
    }
    Ok(Some(SwapBackup { _temp: temp, old }))
}

fn restore(target: &Path, backup: Option<&SwapBackup>) {
    let Some(backup) = backup else {
        return;
    };
    let _ = remove_path(target);
    let _ = fs::rename(&backup.old, target);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn git_ok(args: &[&str], cwd: &Path) {
        let status = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "nit tests")
            .env("GIT_AUTHOR_EMAIL", "nit@example.com")
            .env("GIT_COMMITTER_NAME", "nit tests")
            .env("GIT_COMMITTER_EMAIL", "nit@example.com")
            .status();
        assert!(matches!(status, Ok(s) if s.success()), "git {args:?}");
    }

    fn repo(name: &str, source: &str) -> (TempDir, PathBuf) {
        repo_with_plugin(name, "plugin.lua", source)
    }

    fn repo_with_plugin(name: &str, file: &str, source: &str) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join(name);
        fs::create_dir_all(&repo).unwrap();
        git_ok(&["init", "--quiet", "-b", "main"], &repo);
        write(&repo, file, source);
        git_ok(&["add", "."], &repo);
        git_ok(&["commit", "--quiet", "-m", "first"], &repo);
        (dir, repo)
    }

    fn write(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn demo(name: &str, version: &str) -> String {
        format!(
            r#"return nit.plugin({{
                name = "{name}",
                version = "{version}",
                description = "Demo",
                commands = {{ {{ id = "{name}.ok", title = "OK", run = function() end }} }},
            }})"#
        )
    }

    fn manager() -> (TempDir, PluginManager) {
        let dir = tempfile::tempdir().unwrap();
        let manager = PluginManager::new(dir.path().join("plugins"));
        (dir, manager)
    }

    fn url(repo: &Path) -> String {
        repo.to_string_lossy().into_owned()
    }

    #[test]
    fn add_installs_a_copy_and_records_its_source() {
        let (_repo_dir, repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        write(&repo, "lib/helper.lua", "return 1");
        git_ok(&["add", "."], &repo);
        git_ok(&["commit", "--quiet", "-m", "helper"], &repo);
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: url(&repo),
                path: None,
                reference: None,
            })
            .unwrap();
        assert_eq!(
            (installed.name.as_str(), installed.version.as_str()),
            ("demo", "1.0.0")
        );
        assert_eq!(installed.source.reference, "main");
        assert!(manager.dir().join("demo/plugin.lua").is_file());
        assert!(manager.dir().join("demo/lib/helper.lua").is_file());
        assert!(!manager.dir().join("demo/.git").exists());
        let listed = manager.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "demo");
        assert_eq!(listed[0].version, "1.0.0");
        assert!(listed[0].error.is_none());
        assert_eq!(
            listed[0].source.as_ref().map(|s| s.commit.as_str()),
            Some(installed.source.commit.as_str())
        );
        let lock = fs::read_to_string(manager.lock_path()).unwrap();
        assert!(lock.contains("kind = \"git\""));
        assert!(lock.contains("ref = \"main\""));
    }

    #[test]
    fn add_reads_a_subfolder_and_takes_the_name_from_the_plugin() {
        let (_repo_dir, repo) = repo("mono", &demo("root", "0.1.0"));
        write(&repo, "plugins/linear/plugin.lua", &demo("linear", "0.2.0"));
        git_ok(&["add", "."], &repo);
        git_ok(&["commit", "--quiet", "-m", "mono"], &repo);
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: url(&repo),
                path: Some("plugins/linear".into()),
                reference: Some("main".into()),
            })
            .unwrap();
        assert_eq!(installed.name, "linear");
        assert_eq!(installed.source.path.as_deref(), Some("plugins/linear"));
        assert!(manager.dir().join("linear/plugin.lua").is_file());
    }

    #[test]
    fn add_rejects_a_second_copy_and_an_invalid_plugin() {
        let (_repo_dir, source_repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        let (_dir, manager) = manager();
        manager
            .add(&AddPlugin {
                url: url(&source_repo),
                path: None,
                reference: None,
            })
            .unwrap();
        let e = manager
            .add(&AddPlugin {
                url: url(&source_repo),
                path: None,
                reference: None,
            })
            .unwrap_err();
        assert!(e.contains("already installed"), "{e}");
        let (_broken_dir, broken) = repo(
            "broken-repo",
            r#"return nit.plugin({ name = "bad", commands = { { id = "wrong.ok", title = "OK", run = function() end } } })"#,
        );
        let e = manager
            .add(&AddPlugin {
                url: url(&broken),
                path: None,
                reference: None,
            })
            .unwrap_err();
        assert!(e.contains("must start with"), "{e}");
        assert!(!manager.dir().join("bad").exists());
    }

    #[test]
    fn update_moves_the_ref_and_keeps_the_old_copy_on_failure() {
        let (_repo_dir, repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: url(&repo),
                path: None,
                reference: Some("main".into()),
            })
            .unwrap();
        write(&repo, "plugin.lua", &demo("demo", "1.1.0"));
        git_ok(&["commit", "--quiet", "-am", "bump"], &repo);
        let out = manager.update(Some("demo")).unwrap();
        assert!(matches!(&out[0], Update::Updated { version, .. } if version == "1.1.0"));
        assert!(fs::read_to_string(manager.dir().join("demo/plugin.lua"))
            .unwrap()
            .contains("1.1.0"));
        let commit = match out[0].clone() {
            Update::Updated { to, .. } => to,
            Update::Current { .. } => String::new(),
        };
        assert_ne!(commit, installed.source.commit);
        let current = manager.update(Some("demo")).unwrap();
        assert!(matches!(&current[0], Update::Current { version, .. } if version == "1.1.0"));
        write(&repo, "plugin.lua", "this isn't a plugin");
        git_ok(&["commit", "--quiet", "-am", "break"], &repo);
        assert!(manager.update(Some("demo")).is_err());
        assert!(fs::read_to_string(manager.dir().join("demo/plugin.lua"))
            .unwrap()
            .contains("1.1.0"));
    }

    #[test]
    fn remove_deletes_the_plugin_and_its_lock_entry() {
        let (_repo_dir, repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        let (_dir, manager) = manager();
        manager
            .add(&AddPlugin {
                url: url(&repo),
                path: None,
                reference: None,
            })
            .unwrap();
        manager.remove("demo").unwrap();
        assert!(!manager.dir().join("demo").exists());
        assert_eq!(manager.list().unwrap(), []);
        assert!(manager.remove("demo").is_err());
    }

    #[test]
    fn a_ref_after_the_url_tracks_the_tag_and_updates_stay_on_it() {
        let (_repo_dir, source_repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        git_ok(&["tag", "v1.0.0"], &source_repo);
        write(&source_repo, "plugin.lua", &demo("demo", "2.0.0"));
        git_ok(&["commit", "--quiet", "-am", "bump"], &source_repo);
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: format!("{}#v1.0.0", url(&source_repo)),
                path: None,
                reference: None,
            })
            .unwrap();
        assert_eq!(installed.version, "1.0.0");
        assert_eq!(installed.source.reference, "v1.0.0");
        assert_eq!(installed.source.source, url(&source_repo));
        let out = manager.update(Some("demo")).unwrap();
        assert!(matches!(&out[0], Update::Current { version, .. } if version == "1.0.0"));
        let err = manager
            .add(&AddPlugin {
                url: format!("{}#main", url(&source_repo)),
                path: None,
                reference: Some("main".into()),
            })
            .unwrap_err();
        assert!(err.contains("not both"), "{err}");
    }

    #[test]
    fn a_full_commit_installs_the_pinned_revision() {
        let (_repo_dir, source_repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        let first = git(&["-C", &url(&source_repo), "rev-parse", "HEAD"]).unwrap();
        write(&source_repo, "plugin.lua", &demo("demo", "2.0.0"));
        git_ok(&["commit", "--quiet", "-am", "bump"], &source_repo);
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: url(&source_repo),
                path: None,
                reference: Some(first.clone()),
            })
            .unwrap();
        assert_eq!(installed.version, "1.0.0");
        assert_eq!(installed.source.commit, first);
        assert_eq!(installed.source.reference, first);
    }

    #[cfg(unix)]
    #[test]
    fn a_plugin_with_a_symlink_is_refused() {
        let (_repo_dir, source_repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        std::os::unix::fs::symlink("/etc/passwd", source_repo.join("link")).unwrap();
        git_ok(&["add", "link"], &source_repo);
        git_ok(&["commit", "--quiet", "-m", "link"], &source_repo);
        let (_dir, manager) = manager();
        let err = manager
            .add(&AddPlugin {
                url: url(&source_repo),
                path: None,
                reference: None,
            })
            .unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert!(!manager.dir().join("demo").exists());
    }

    #[test]
    fn add_installs_a_registered_plugin() {
        let (_repo_dir, source_repo) = repo_with_plugin(
            "registered-repo",
            "plugin.lua",
            r#"
            local nit = require("nit")
            nit.plugin {
                name = "registered-demo",
                version = "1.2.0",
                description = "Registered demo",
            }
            nit.command("ok", { title = "OK" }, function(ctx) end)
            "#,
        );
        let (_dir, manager) = manager();
        let installed = manager
            .add(&AddPlugin {
                url: url(&source_repo),
                path: None,
                reference: None,
            })
            .unwrap();
        assert_eq!(installed.name, "registered-demo");
        assert_eq!(installed.version, "1.2.0");
        let listed = manager.list().unwrap();
        assert_eq!(listed[0].version, "1.2.0");
        assert!(listed[0].error.is_none());
    }

    #[test]
    fn update_skips_nothing_for_local_plugins() {
        let (_dir, manager) = manager();
        fs::create_dir_all(manager.dir().join("local")).unwrap();
        write(
            &manager.dir().join("local"),
            "plugin.lua",
            &demo("local", "1.0.0"),
        );
        assert!(manager.update(Some("local")).is_err());
        assert_eq!(manager.list().unwrap()[0].name, "local");
    }

    #[test]
    fn a_refused_path_cannot_leave_the_repository() {
        let (_repo_dir, repo) = repo("demo-repo", &demo("demo", "1.0.0"));
        let err = plugin_dir(&repo, Some("../outside")).unwrap_err();
        assert!(err.contains("must stay inside"), "{err}");
    }
}
