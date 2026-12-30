//! What a review is opened from: the folder, the base and how it was asked for. Remembered, so
//! a closed review reopens and the Launchpad can list it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::REMEMBERED;
use nit_app::error::explained;
use nit_app::progress::Say;
use nit_app::store::data_dir;
use nit_app::term;
use nit_app::types::now_ms;
use nit_repo::{checkout, git};

/// What a review is, saved so it can be reopened: after it was closed for idleness, or by the
/// next daemon, at the same address.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    pub id: String,
    /// The folder under review (a pull request's own worktree), and the clone nit was run in.
    pub root: PathBuf,
    pub clone: PathBuf,
    pub base: String,
    pub pr: Option<u64>,
    /// A pull request opened in its own worktree: its title, branch and base as GitHub names them.
    pub title: Option<String>,
    pub head: Option<String>,
    pub base_name: Option<String>,
    /// Filled in when the review loads: `project:branch` (what its drafts are kept under), the
    /// branch, and the repository on its forge (`owner/name` at `host`).
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub opened_at: i64,
    /// When it was archived: kept, but off the Launchpad's list until it opens again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    /// Said once, where the review was asked for, and not remembered: its checkout is behind
    /// the pull request and nit left it there (`checkout::Opened::behind`).
    #[serde(skip)]
    pub behind: Option<String>,
    /// Its checkout is a worktree that already had the branch, not one nit made
    /// (`checkout::Opened::reused`).
    #[serde(skip)]
    pub reused: bool,
    /// The base is the origin's default branch because the host wasn't asked which branch the
    /// pull request is against (`checkout::Opened::base_assumed`).
    #[serde(default)]
    pub base_assumed: bool,
    /// The pull request's own base, while its review is compared with another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_base: Option<String>,
}

impl Spec {
    /// The review of `root` (a worktree of `clone`, or `clone` itself) against `base`, with no
    /// pull request: its other parts are filled in as it loads.
    pub(super) fn of(root: PathBuf, clone: PathBuf, base: String) -> Self {
        Self {
            id: review_id(&root, &base),
            root,
            clone,
            base,
            pr: None,
            title: None,
            head: None,
            base_name: None,
            key: String::new(),
            branch: String::new(),
            repo: None,
            host: None,
            opened_at: now_ms(),
            archived_at: None,
            behind: None,
            reused: false,
            base_assumed: false,
            pr_base: None,
        }
    }

    /// This review as its folder now is, on `branch`: one opened for a pull request whose folder
    /// has moved to another branch is no longer that pull request's (a review is kept by folder).
    #[must_use]
    pub(super) fn on_branch(mut self, branch: &str) -> Self {
        let moved = !self.branch.is_empty() && self.branch != branch;
        if moved {
            self.pr = None;
            self.title = None;
            self.head = None;
            self.base_name = None;
            self.base_assumed = false;
            self.pr_base = None;
            branch.clone_into(&mut self.branch);
        }
        self
    }

    /// The same folder compared with `base`: another review, at another address. A pull request's
    /// stays that pull request's, and remembers the base it is really against.
    #[must_use]
    pub(super) fn against(&self, base: String) -> Self {
        let own = self.own_base();
        Self {
            id: review_id(&self.root, &base),
            pr_base: own.filter(|own| *own != base).map(str::to_owned),
            base,
            ..self.clone()
        }
    }

    /// The base of the pull request this review was opened for.
    pub(super) fn own_base(&self) -> Option<&str> {
        self.title.as_ref()?;
        Some(self.pr_base.as_ref().unwrap_or(&self.base))
    }

    /// The clone to check its pull request out in again, when the worktree nit made for it is gone.
    pub(super) fn reopens_in(&self) -> Option<&Path> {
        let is_gone = self.title.is_some() && !self.root.is_dir() && self.clone.is_dir();
        is_gone.then_some(&self.clone)
    }

    /// Whether `opened` takes this one's place: its own review opened again, or its pull request
    /// checked out somewhere else since its folder went. Its drafts are kept by branch, not here.
    fn is_replaced_by(&self, opened: &Self) -> bool {
        self.id == opened.id
            || (self.pr == opened.pr && self.clone == opened.clone && self.reopens_in().is_some())
    }

    /// The branch and base as the banner and the Launchpad name them.
    pub(super) fn shown(&self) -> (String, String) {
        let name = self.base_name.as_ref().filter(|_| self.pr_base.is_none());
        (
            self.head.clone().unwrap_or_else(|| self.branch.clone()),
            name.unwrap_or(&self.base).clone(),
        )
    }
}

/// A review's id: the same folder and base always get the same one, so a tab's address and its
/// local backups outlive the daemon.
#[must_use]
pub fn review_id(root: &Path, base: &str) -> String {
    nit_app::id::hex(&Sha256::digest(format!("{}\0{base}", root.display()).as_bytes())[..6])
}

fn specs_file() -> PathBuf {
    data_dir().join("reviews.json")
}

/// The remembered reviews, most recently opened first.
#[must_use]
pub fn specs() -> Vec<Spec> {
    let mut specs: Vec<Spec> = std::fs::read_to_string(specs_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    specs.sort_by_key(|s| std::cmp::Reverse(s.opened_at));
    specs
}

/// The remembered review `id`.
#[must_use]
pub fn find(id: &str) -> Option<Spec> {
    specs().into_iter().find(|s| s.id == id)
}

pub(super) fn remember(spec: &Spec) {
    let mut specs = specs();
    specs.retain(|s| !s.is_replaced_by(spec));
    specs.insert(0, spec.clone());
    specs.truncate(REMEMBERED);
    save(&specs);
}

/// Forgets the reviews whose folders were in `folders`, removed with them.
pub(super) fn forget_in(folders: &[PathBuf]) {
    let mut specs = specs();
    let before = specs.len();
    specs.retain(|s| !folders.iter().any(|f| s.root.starts_with(f)));
    if specs.len() != before {
        save(&specs);
    }
}

/// Archives the review `id`, or brings it back. False when nit doesn't remember it.
pub(super) fn archive(id: &str, archived: bool) -> bool {
    let mut specs = specs();
    let Some(spec) = specs.iter_mut().find(|s| s.id == id) else {
        return false;
    };
    spec.archived_at = archived.then(now_ms);
    save(&specs);
    true
}

fn save(specs: &[Spec]) {
    // Written beside, then renamed over: a crash never leaves half a file.
    let file = specs_file();
    let next = file.with_extension("json.new");
    let written = serde_json::to_string_pretty(specs)
        .map_err(std::io::Error::other)
        .and_then(|t| std::fs::write(&next, t))
        .and_then(|()| std::fs::rename(&next, &file));
    if let Err(e) = written {
        term::warn(&format!("Couldn't remember the review for reopening: {e}"));
    }
}

/// What `nit [target]` in `cwd` asks to review: the folder, its base, and the pull request. A
/// pull request is checked out in its own worktree, with `checkout` when the run that asks was
/// given a command for it (`NIT_COMMANDS_CHECKOUT` in its own environment, not this server's).
/// `say` is told of each step.
///
/// # Errors
/// Explained: not a repository, a pull request that can't be opened, a base that isn't there.
pub async fn resolve(
    cwd: &Path,
    arg: Option<&str>,
    forced_pr: Option<u64>,
    checkout: Option<&str>,
    say: &Say,
) -> anyhow::Result<Spec> {
    let Some(here) = git::repo_root(cwd).await else {
        return Err(explained(
            "This isn't a git repository",
            Some(format!("{} isn't inside one.", term::tilde(cwd))),
            "Run nit from inside the repository you want to review.",
        ));
    };
    // `nit 2227`, `nit #2227` or `nit <pr-url>` reviews a pull request in its own worktree.
    let opened = match checkout::parse_pr_arg(arg) {
        Some(pr) => Some(checkout::checkout_pr(&here, &pr, checkout, say).await?),
        None => None,
    };
    let root = opened
        .as_ref()
        .map_or_else(|| here.clone(), |o| o.path.clone());
    let base = match &opened {
        Some(o) => o.base.clone(),
        None => git::resolve_base(&root, arg).await?,
    };
    Ok(Spec {
        pr: opened.as_ref().map(|o| o.number).or(forced_pr),
        title: opened.as_ref().map(|o| o.title.clone()),
        head: opened.as_ref().map(|o| o.head.clone()),
        base_name: opened.as_ref().map(|o| o.base_name.clone()),
        reused: opened.as_ref().is_some_and(|o| o.reused),
        base_assumed: opened.as_ref().is_some_and(|o| o.base_assumed),
        behind: opened.and_then(|o| o.behind),
        ..Spec::of(root, here, base)
    })
}

/// Opens what a page names to review: a pull request as `nit <pr>`, a branch on its own in its
/// own worktree against its base, or a commit on its own (detached, against its first parent).
/// A branch or commit never uses the clone's own checkout or its uncommitted changes.
///
/// # Errors
/// Explained: a target that names no branch, commit or pull request; a pull request that can't
/// be checked out; or a worktree that couldn't be made.
pub async fn resolve_alone(clone: &Path, target: &str, say: &Say) -> anyhow::Result<Spec> {
    let target = target.trim();
    if checkout::parse_pr_arg(Some(target)).is_some() {
        return resolve(clone, Some(target), None, None, say).await;
    }
    if checkout::branch_exists(clone, target).await {
        let (path, reused) = checkout::checkout_branch(clone, target).await?;
        let mut spec = resolve(&path, None, None, None, say).await?;
        spec.clone = clone.to_path_buf();
        spec.reused = reused;
        return Ok(spec);
    }
    let (path, base) = checkout::checkout_commit(clone, target).await?;
    Ok(Spec::of(path, clone.to_path_buf(), base))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr_review() -> Spec {
        Spec {
            id: "x".into(),
            root: PathBuf::from("/src/app-fix-old"),
            clone: PathBuf::from("/src/app"),
            base: "origin/main".into(),
            pr: Some(2319),
            title: Some("fix: old".into()),
            head: Some("fix/old".into()),
            base_name: Some("main".into()),
            key: "p:fix/old".into(),
            branch: "fix/old".into(),
            repo: None,
            host: None,
            opened_at: 0,
            archived_at: None,
            behind: None,
            reused: false,
            base_assumed: false,
            pr_base: None,
        }
    }

    #[test]
    fn a_pull_request_compared_with_another_base_is_still_it_and_comes_back() {
        let pr = pr_review();
        let other = pr.against("origin/release".into());
        assert_ne!(other.id, pr.id);
        assert_eq!(
            (other.pr, other.title.as_deref()),
            (Some(2319), Some("fix: old"))
        );
        assert_eq!(other.own_base(), Some("origin/main"));
        assert_eq!(other.shown().1, "origin/release");
        // From one other base to a second, its own is still remembered.
        let second = other.against("HEAD".into());
        assert_eq!(second.own_base(), Some("origin/main"));
        let back = second.against("origin/main".into());
        assert_eq!(
            (back.pr_base.as_deref(), back.shown().1.as_str()),
            (None, "main")
        );
        assert_eq!(back.id, review_id(&pr.root, "origin/main"));
        // A branch's review has no base of its own.
        let branch = Spec {
            title: None,
            pr: None,
            ..pr
        };
        assert_eq!(branch.against("HEAD".into()).pr_base, None);
    }

    /// A worktree reviewed as #2319 that moves on to another branch no longer has that pull
    /// request's number, title or description.
    #[test]
    fn a_pull_requests_review_on_another_branch_is_no_longer_that_pull_requests() {
        let kept = pr_review().on_branch("fix/old");
        assert_eq!(
            (kept.pr, kept.title.as_deref()),
            (Some(2319), Some("fix: old"))
        );
        let moved = pr_review().on_branch("ada/rate-limit-429");
        assert_eq!(
            (
                moved.pr,
                moved.title.clone(),
                moved.head.clone(),
                moved.base_name.clone()
            ),
            (None, None, None, None)
        );
        assert_eq!(moved.shown().0, "ada/rate-limit-429");
        // A fork's pull request is checked out as pr-<number>.
        let fork = Spec {
            head: Some("their-branch".into()),
            branch: "pr-2319".into(),
            ..pr_review()
        };
        assert_eq!(fork.on_branch("pr-2319").pr, Some(2319));
        // A spec not opened yet has no branch to compare: as it is.
        let fresh = Spec {
            branch: String::new(),
            ..pr_review()
        };
        assert_eq!(fresh.on_branch("anything").pr, Some(2319));
    }

    #[test]
    fn a_pull_request_whose_folder_is_gone_opens_again_in_its_clone_and_leaves_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path
        };
        let kept = Spec {
            clone: at("app"),
            root: at("app-fix-old"),
            ..pr_review()
        };
        let again = Spec {
            id: "y".into(),
            root: at("app-fix-old-2"),
            ..kept.clone()
        };
        assert_eq!(kept.reopens_in(), None);
        assert!(!kept.is_replaced_by(&again));
        std::fs::remove_dir(&kept.root).unwrap();
        assert_eq!(kept.reopens_in(), Some(kept.clone.as_path()));
        assert!(kept.is_replaced_by(&again));
        let other = Spec {
            pr: Some(7),
            ..again
        };
        assert!(!kept.is_replaced_by(&other));
        // A branch's review is in a folder of yours: nit doesn't make it again.
        let branch = Spec {
            title: None,
            pr: None,
            ..kept
        };
        assert_eq!(branch.reopens_in(), None);
    }

    #[tokio::test]
    async fn a_commit_opens_alone_without_the_clones_local_changes() {
        let dir = tempfile::tempdir().unwrap();
        let clone = dir.path().join("app");
        std::fs::create_dir(&clone).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&clone)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "a@b"]);
        git(&["config", "user.name", "A"]);
        std::fs::write(clone.join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::write(clone.join("a.txt"), "two\n").unwrap();
        git(&["commit", "-qam", "change"]);
        let sha = git(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::write(clone.join("a.txt"), "local\n").unwrap();
        std::fs::write(clone.join("mine.txt"), "mine\n").unwrap();

        let spec = resolve_alone(&clone, &sha, &nit_app::progress::unsaid)
            .await
            .unwrap();
        assert_eq!(spec.base, base);
        assert_ne!(
            std::fs::canonicalize(&spec.root).unwrap(),
            std::fs::canonicalize(&clone).unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(spec.root.join("a.txt")).unwrap(),
            "two\n"
        );
        assert!(!spec.root.join("mine.txt").exists());
        assert_eq!(
            std::fs::read_to_string(clone.join("a.txt")).unwrap(),
            "local\n"
        );
    }

    #[test]
    fn the_same_folder_and_base_get_the_same_id() {
        let a = review_id(Path::new("/src/nit"), "abc");
        assert_eq!(a, review_id(Path::new("/src/nit"), "abc"));
        assert_eq!(a.len(), 12);
        assert_ne!(a, review_id(Path::new("/src/nit"), "def"));
        assert_ne!(a, review_id(Path::new("/src/other"), "abc"));
    }
}
