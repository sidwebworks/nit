//! What the security scan needs around the scanners themselves: finding a program on your PATH,
//! Trivy's database check, and the settings that turn Trivy's work off. Scanner declarations
//! live in plugins, bundled and yours, and never come from a repository's files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;

use nit_app::conf::settings::Security;

/// Whether `id` is off for a reason the settings give: Trivy with nothing to look for.
pub(crate) fn has_nothing_to_do(id: &str, security: &Security) -> bool {
    id == "trivy" && security.trivy.scanners.is_empty()
}

/// Trivy needs its vulnerability database to scan dependencies: a large first download, which
/// you're asked about first. Its other downloads are small, and aren't.
pub(crate) fn needs_database(id: &str, security: &Security) -> bool {
    id == "trivy"
        && security
            .trivy
            .scanners
            .contains(&nit_app::conf::settings::TrivyScanner::Vuln)
}

/// A program by its full path, or by its name on your PATH.
pub(crate) fn find(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    nit_app::env::on_path(program)
}

/// The worktrees whose Trivy is known to have its database: it's asked only until it has. By
/// worktree, as a repository's `trivy.yaml` can give Trivy its own cache folder.
static HAS_DATABASE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Whether Trivy (`program`) has its vulnerability database, by its own word (`trivy version`)
/// in `root`.
pub(crate) async fn has_database(program: &Path, root: &Path) -> bool {
    if nit_app::sync::lock(&HAS_DATABASE).contains(root) {
        return true;
    }
    let asked = tokio::process::Command::new(program)
        .args(["version", "--format", "json"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let said = match tokio::time::timeout(std::time::Duration::from_secs(15), asked).await {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    };
    let has = downloaded(&said);
    if has {
        nit_app::sync::lock(&HAS_DATABASE).insert(root.to_path_buf());
    }
    has
}

/// Whether `trivy version --format json` names a vulnerability database. An answer nit can't read
/// counts as yes: Trivy then scans, and says itself what's wrong.
pub(crate) fn downloaded(version: &str) -> bool {
    serde_json::from_str::<Value>(version.trim()).map_or(true, |said| {
        said.get("VulnerabilityDB").is_some_and(|db| !db.is_null())
    })
}
