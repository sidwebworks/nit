//! git: read in-process with gix where a read is frequent (a file at a commit, the origin, HEAD),
//! and run as a child process for everything else: the list of changed files and their renames,
//! anything that changes the checkout or talks to a remote. The review's patch is put together
//! from these in [`crate::assemble`].

use std::collections::{HashMap, HashSet};

use ahash::AHashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::LazyLock;

use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use nit_app::error::NitError;
use nit_app::sync::{lock, Recent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl Remote {
    /// Its page on the host.
    #[must_use]
    pub fn web(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.name)
    }

    /// Where it is cloned from over HTTPS.
    #[must_use]
    pub fn clone_url(&self) -> String {
        format!("{}.git", self.web())
    }

    /// `host/owner/name` in lower case: the same repository however its origin is spelled.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.name).to_lowercase()
    }
}

/// What makes git read every path it is given as that file's name, never as a pattern: nit
/// names files, and `app/[id]/page.tsx` must not also mean `app/i/page.tsx`.
pub(crate) const LITERAL_PATHS: (&str, &str) = ("GIT_LITERAL_PATHSPECS", "1");

/// Variables that point git at another repository than `dir`'s: one inherited from a hook or a
/// shell would make nit read, or write, the wrong one.
const LOCATION_VARS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// git in `dir`, on `dir`'s repository. Optional locks are off: nit's reads run in the
/// background, and a `status` that refreshes the index takes `index.lock` from the user's own
/// `git commit`. It never asks for a password: nobody is at the terminal nit runs in, so a remote
/// that wants one is a failure.
pub(crate) fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for var in LOCATION_VARS {
        cmd.env_remove(var);
    }
    quiet(cmd, dir)
}

/// [`command`] with none of the `GIT_*` variables nit was started with: for a repository of nit's
/// own, which config, a namespace or anything else the environment sets for git must not reach.
pub(crate) fn isolated(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for (var, _) in std::env::vars_os() {
        if var.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(var);
        }
    }
    quiet(cmd, dir)
}

fn quiet(mut cmd: Command, dir: &Path) -> Command {
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(dir)
        .stdin(Stdio::null());
    cmd
}

/// git in `dir`, or `None` when git can't be started.
pub async fn run<I, S>(dir: &Path, args: I) -> Option<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    command(dir)
        .args(args)
        .env(LITERAL_PATHS.0, LITERAL_PATHS.1)
        .output()
        .await
        .ok()
}

/// The bytes git printed, or `None` when it failed: for an answer where nothing printed means
/// something.
pub(crate) async fn stdout<I, S>(dir: &Path, args: I) -> Option<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = run(dir, args).await?;
    out.status.success().then_some(out.stdout)
}

/// Whether git ran and succeeded.
pub(crate) async fn succeeds<I, S>(dir: &Path, args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(dir, args).await.is_some_and(|o| o.status.success())
}

/// Why git didn't do what it was asked.
#[derive(Debug, thiserror::Error)]
pub enum Failed {
    #[error("git could not be started.")]
    NotStarted,
    /// git's own words: what it printed to stderr.
    #[error("{0}")]
    Said(String),
}

/// What git printed, or why it failed in its own words.
///
/// # Errors
/// When git can't be started or fails.
pub(crate) async fn checked<I, S>(dir: &Path, args: I) -> Result<String, Failed>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = command(dir);
    cmd.args(args).env(LITERAL_PATHS.0, LITERAL_PATHS.1);
    finished(cmd).await
}

/// `cmd` run to its end, as [`checked`] tells it.
///
/// # Errors
/// When it can't be started or fails.
pub(crate) async fn finished(mut cmd: Command) -> Result<String, Failed> {
    outcome(cmd.output().await.ok())
}

/// What git printed when it ran (`out`), or why it failed, as [`checked`] tells it.
///
/// # Errors
/// When git couldn't be started or failed.
pub(crate) fn outcome(out: Option<Output>) -> Result<String, Failed> {
    let o = out.ok_or(Failed::NotStarted)?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        Err(Failed::Said(
            String::from_utf8_lossy(&o.stderr).trim().to_owned(),
        ))
    }
}

/// git in `dir` with `input` on its input: what it printed, `None` unless it succeeded.
pub(crate) async fn with_input<I, S>(dir: &Path, args: I, input: &[u8]) -> Option<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = command(dir);
    cmd.args(args);
    fed(cmd, input).await
}

/// `cmd` with `input` on its input, as [`with_input`] runs it. Dropped, it stops the process.
pub(crate) async fn fed(mut cmd: Command, input: &[u8]) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let stdin = child.stdin.take();
    // Written while its output is read: much input would fill both pipes and stall git.
    let write = async move {
        if let Some(mut stdin) = stdin {
            // A git that stops reading early still prints what it read.
            let _ = stdin.write_all(input).await;
        }
    };
    let ((), out) = tokio::join!(write, child.wait_with_output());
    let out = out.ok()?;
    out.status.success().then_some(out.stdout)
}

/// The commit `name` is, in full; `None` when it names none here.
pub(crate) async fn commit(root: &Path, name: &str) -> Option<String> {
    let commit = format!("{name}^{{commit}}");
    let args = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &commit,
    ];
    let sha = out(root, args).await;
    (!sha.is_empty()).then_some(sha)
}

/// Whether commit `old` is in `new`'s history (or is `new`).
pub async fn is_ancestor(root: &Path, old: &str, new: &str) -> bool {
    succeeds(root, ["merge-base", "--is-ancestor", old, new]).await
}

/// How many commits `revs` names (`a..b`, `HEAD --not x`); `None` when git can't tell.
pub(crate) async fn count(root: &Path, revs: &[&str]) -> Option<u64> {
    let args = ["rev-list", "--count"]
        .into_iter()
        .chain(revs.iter().copied());
    out(root, args).await.parse().ok()
}

/// What git printed, trimmed. A command that fails isn't an error: it gives what it printed,
/// usually nothing.
pub async fn out<I, S>(dir: &Path, args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(dir, args)
        .await
        .map_or_default(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// The repository at `root`, opened for one read: about 0.2 ms on a large repository, against
/// 10 ms or more to start git. For what must see the config as it is now (a patch's settings);
/// reads of objects go through [`with_repo`], which keeps the repository open.
pub(crate) fn repo(root: &Path) -> Option<gix::Repository> {
    gix::open(root).ok()
}

/// HEAD's commit, in full; empty when there is none (an empty repository, or no repository).
pub async fn head(root: &Path) -> String {
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        repo(&root)
            .and_then(|r| r.head_id().ok().map(|id| id.to_string()))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default()
}

/// The URL `git remote get-url <name>` prints: the fetch URL, with `insteadOf` applied.
fn remote_url(root: &Path, name: &str) -> Option<String> {
    let r = repo(root)?;
    let remote = r.find_remote(name).ok()?;
    let url = remote.url(gix::remote::Direction::Fetch)?;
    Some(url.to_bstring().to_string())
}

/// `refs/remotes/<remote>/HEAD`'s branch, as `git symbolic-ref --short` names it (`origin/main`).
pub(crate) fn remote_head(root: &Path, remote: &str) -> Option<String> {
    let r = repo(root)?;
    let reference = r
        .find_reference(format!("refs/remotes/{remote}/HEAD").as_str())
        .ok()?;
    let target = reference.target().try_name()?.as_bstr().to_string();
    target.strip_prefix("refs/remotes/").map(str::to_owned)
}

/// Whether git tracks `path` (it's in the index).
#[must_use]
pub fn tracked(root: &Path, path: &str) -> bool {
    repo(root)
        .and_then(|r| r.index_or_empty().ok())
        .is_some_and(|index| index.entry_by_path(path.into()).is_some())
}

/// The top of the repository `cwd` is in.
pub async fn repo_root(cwd: &Path) -> Option<PathBuf> {
    let top = out(cwd, ["rev-parse", "--show-toplevel"]).await;
    (!top.is_empty()).then(|| PathBuf::from(top))
}

/// Whether `git_ref` names a commit here.
pub async fn exists(root: &Path, git_ref: &str) -> bool {
    commit(root, git_ref).await.is_some()
}

/// The files whose working copy isn't what `commit` has, by name; `None` when the commit isn't in
/// this clone. A file `commit` has and git doesn't track here is one of them.
pub async fn unlike(root: &Path, commit: &str) -> Option<HashSet<String>> {
    if !exists(root, commit).await {
        return None;
    }
    let args = ["diff", "--name-only", "--no-renames", "-z", "--no-ext-diff"];
    let diff = stdout(root, args.into_iter().chain([commit, "--"])).await?;
    crate::listing::names(&diff)
}

/// How a file changed: for each change, where it starts and how many lines it has in the file
/// before, and the same in the file after. `git diff -U0`'s hunks.
pub type Changes = Vec<((u32, u32), (u32, u32))>;

/// How `path` changed from `commit` to its working copy: nit's diff settings ([`PATCH`]), and no
/// context, as only the hunks' places are read.
pub(crate) async fn changes_since(root: &Path, commit: &str, path: &str) -> Option<Changes> {
    let asked = ["-U0", "--no-renames", commit, "--", path];
    let diff = stdout(root, PATCH.into_iter().chain(asked)).await?;
    Some(
        String::from_utf8_lossy(&diff)
            .lines()
            .filter_map(hunk_header)
            .collect(),
    )
}

/// `@@ -a,b +c,d @@`: `((a, b), (c, d))`. A count left out is 1.
fn hunk_header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let range = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let before = range(parts.next()?)?;
    let after = range(parts.next()?.strip_prefix('+')?)?;
    Some((before, after))
}

/// Where line `line` of the file before `changes` (from [`changes_since`]) is after them; `None`
/// when a change took it out.
#[must_use]
pub(crate) fn follow_line(line: u32, changes: &Changes) -> Option<u32> {
    moved(
        line,
        changes.iter().map(|&(before, after)| (before, after.1)),
    )
}

/// Where line `line` of the file after `changes` was before them; `None` when a change put it in.
#[must_use]
pub(crate) fn line_before(line: u32, changes: &Changes) -> Option<u32> {
    moved(
        line,
        changes.iter().map(|&(before, after)| (after, before.1)),
    )
}

/// `line` moved through changes given as where each starts and how many lines it has on the side
/// `line` is on, and how many it has on the other.
fn moved(line: u32, changes: impl Iterator<Item = ((u32, u32), u32)>) -> Option<u32> {
    let mut at = i64::from(line);
    for ((start, taken), put) in changes {
        // With nothing taken, `start` is the line the new ones come after.
        let after = if taken == 0 { start } else { start + taken - 1 };
        if taken > 0 && (start..=after).contains(&line) {
            return None;
        }
        if line > after {
            at += i64::from(put) - i64::from(taken);
        }
    }
    u32::try_from(at).ok()
}

/// The branch to diff against: `named` when given (or origin's copy of it), else origin's
/// default branch, else main/master.
///
/// # Errors
/// With an explained failure when `named` is not a branch or commit.
pub async fn resolve_base(root: &Path, named: Option<&str>) -> anyhow::Result<String> {
    if let Some(named) = named {
        if exists(root, named).await {
            return Ok(named.to_owned());
        }
        let remote = format!("origin/{named}");
        if exists(root, &remote).await {
            return Ok(remote);
        }
        return Err(NitError::new(
            format!("There's no branch or commit called {named}"),
            Some("It isn't here, and origin doesn't have it either.".into()),
            Some("Fetch it first: git fetch origin".into()),
        )
        .into());
    }
    let head = remote_head(root, "origin");
    let first = head.as_deref().unwrap_or("main");
    for candidate in [first, "origin/main", "main", "origin/master", "master"] {
        if exists(root, candidate).await {
            return Ok(candidate.to_owned());
        }
    }
    Err(NitError::new(
        "Couldn't tell which branch to compare against",
        Some("This repository has no origin default branch, main or master.".into()),
        Some("Name it: nit <branch>".into()),
    )
    .into())
}

/// A branch and the commit it ends in.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Branch {
    pub name: String,
    pub subject: String,
    /// When that commit was made, in milliseconds.
    pub at: i64,
    /// The branch checked out has all of it: there is nothing on it to review from here.
    pub merged: bool,
}

/// The branches there are beside the one checked out, the most recently committed to first:
/// this clone's own, and those of its remotes as last fetched.
pub async fn branches(root: &Path) -> Vec<Branch> {
    let merged = [
        "for-each-ref",
        "--merged=HEAD",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ];
    let listed = out(
        root,
        [
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(symref)%09%(committerdate:unix)%09%(contents:subject)",
            "refs/heads",
            "refs/remotes",
        ],
    );
    let (here, merged, listed) = tokio::join!(current_branch(root), out(root, merged), listed);
    let merged: HashSet<&str> = merged.lines().collect();
    listed
        .lines()
        .filter_map(|l| {
            // A symbolic ref (`origin/HEAD`) is another branch's name, which is listed as itself.
            let mut parts = l.splitn(4, '\t');
            let (full, symbolic) = (parts.next()?, parts.next()?);
            let at = parts.next()?.parse::<i64>().unwrap_or_default() * 1000;
            let subject = parts.next().unwrap_or_default().to_owned();
            let name = match full.strip_prefix("refs/heads/") {
                Some(own) if own == here => return None,
                Some(own) => own,
                None => full.strip_prefix("refs/remotes/")?,
            };
            symbolic.is_empty().then(|| Branch {
                name: name.to_owned(),
                subject,
                at,
                merged: merged.contains(full),
            })
        })
        .collect()
}

pub async fn merge_base(root: &Path, base: &str) -> Option<String> {
    let sha = out(root, ["merge-base", base, "HEAD"]).await;
    (!sha.is_empty()).then_some(sha)
}

pub async fn current_branch(root: &Path) -> String {
    let name = out(root, ["rev-parse", "--abbrev-ref", "HEAD"]).await;
    if name == "HEAD" {
        out(root, ["rev-parse", "--short", "HEAD"]).await
    } else {
        name
    }
}

static SCHEME: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").unwrap_or_else(|_| unreachable!())
});
static SCP: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(?:[^@/]+@)?([^/:]+):(.+)$").unwrap_or_else(|_| unreachable!())
});

/// owner/name from an origin URL in any form git accepts: `git@host:o/r.git`, `https://host/o/r`,
/// `ssh://git@host:port/o/r`. GitHub's SSH-over-443 host (ssh.github.com) means github.com.
#[must_use]
fn parse_remote(url: &str) -> Option<Remote> {
    let u = url.trim();
    let u = u.strip_prefix("git+").unwrap_or(u);
    let (host, path) = if let Some(scheme) = SCHEME.find(u) {
        let rest = &u[scheme.end()..];
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
        let host = authority.rsplit('@').next().unwrap_or(authority);
        (host.split(':').next().unwrap_or(host), path)
    } else {
        let caps = SCP.captures(u)?;
        (caps.get(1)?.as_str(), caps.get(2)?.as_str())
    };
    let path = path.trim_matches('/');
    let mut parts = path.strip_suffix(".git").unwrap_or(path).split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || host.is_empty() {
        return None;
    }
    let host = host.to_lowercase();
    Some(Remote {
        host: if host == "ssh.github.com" {
            "github.com".into()
        } else {
            host
        },
        owner: owner.into(),
        name: name.into(),
    })
}

/// The origin's default branch, by git alone: what this clone recorded as `origin/HEAD`, else
/// what the origin answers, else `main`.
pub(crate) async fn default_branch(root: &Path) -> String {
    let recorded = remote_head(root, "origin");
    if let Some(name) = recorded.as_deref().and_then(|r| r.strip_prefix("origin/")) {
        return name.to_owned();
    }
    // "ref: refs/heads/main\tHEAD"
    let asked = out(root, ["ls-remote", "--symref", "origin", "HEAD"]).await;
    asked
        .lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("main")
        .to_owned()
}

/// The repo's origin remote, or `None` when it has none nit can read.
pub async fn origin(root: &Path) -> Option<Remote> {
    let root = root.to_owned();
    let url = tokio::task::spawn_blocking(move || remote_url(&root, "origin"))
        .await
        .ok()
        .flatten()?;
    parse_remote(&url)
}

/// The repository's main worktree folder, even from a linked worktree elsewhere. `None` when git
/// can't say.
pub async fn main_root(root: &Path) -> Option<PathBuf> {
    let common = stdout(
        root,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    let common = String::from_utf8(common).ok()?;
    let common = common.trim();
    if common.is_empty() {
        return None;
    }
    Path::new(common).parent().map(Path::to_path_buf)
}

/// What a host runs, which decides how it writes its addresses and where it keeps a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    GitHub,
    GitLab,
    Bitbucket,
    Gitea,
}

impl Host {
    /// By the host's name. One nit doesn't know is taken as GitHub: GitHub Enterprise has any
    /// name, and GitLab sends GitHub's shape of address on to its own.
    #[must_use]
    pub(crate) fn of(host: &str) -> Self {
        match host {
            h if h.contains("gitlab") => Self::GitLab,
            h if h.contains("bitbucket") => Self::Bitbucket,
            h if h.contains("gitea") || h.contains("codeberg") || h.contains("forgejo") => {
                Self::Gitea
            }
            _ => Self::GitHub,
        }
    }

    /// As a person names it.
    #[must_use]
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket => "Bitbucket",
            Self::Gitea => "Gitea",
        }
    }

    /// As the page names it (`HostWeb.kind`).
    #[must_use]
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Bitbucket => "bitbucket",
            Self::Gitea => "gitea",
        }
    }
}

/// Where the repository is on its host, from the origin's address and the branch's upstream:
/// no sign-in, no API. `base` is the branch the review compares against, and `pr` the pull
/// request it was opened for.
pub async fn host_web(root: &Path, base: &str, pr: Option<u64>) -> Option<nit_app::types::HostWeb> {
    let remote = origin(root).await?;
    let branch = current_branch(root).await;
    let detached = branch.is_empty() || branch == "HEAD";
    let upstream = out(
        root,
        [
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await;
    // A branch that tracks the base itself (made from it, never pushed) has no commit of its own there.
    // The default branch too, whatever the base is: a review can be compared with something else.
    let default = remote_head(root, "origin").unwrap_or_default();
    let on_default = upstream == default && default.strip_prefix("origin/") != Some(&branch);
    let pushed = !upstream.is_empty() && upstream != base && !on_default;
    let commit = if detached {
        // A pull request's worktree: its head came from the host.
        out(root, ["rev-parse", "HEAD"]).await
    } else if pushed {
        out(
            root,
            ["rev-parse", "--verify", "--quiet", "@{upstream}^{commit}"],
        )
        .await
    } else {
        String::new()
    };
    Some(nit_app::types::HostWeb {
        url: remote.web(),
        kind: Host::of(&remote.host).code(),
        host: remote.host,
        commit: (!commit.is_empty()).then_some(commit),
        branch: (pushed && !detached).then(|| {
            upstream
                .split_once('/')
                .map_or_else(|| upstream.clone(), |(_, name)| name.to_owned())
        }),
        pr,
    })
}

/// A stable id for the repository, shared by its clones and worktrees: the origin's
/// host/owner/name, else the first commit.
pub async fn project_id(root: &Path) -> String {
    let key = match origin(root).await {
        Some(r) => r.key(),
        None => out(root, ["rev-list", "--max-parents=0", "HEAD"]).await,
    };
    let hex = format!("{:x}", Sha1::digest(key.as_bytes()));
    hex[..16].to_owned()
}

/// How nit asks git for a patch it reads itself: `git <these> <what to compare>`. Your own git
/// settings are for the diffs you read. A patch nit parses always names its files `a/` and
/// `b/`, keeps a blank context line's space, shows a submodule as its commit, and holds the
/// file's own lines (no external program, no text conversion), so a line in it is a line of
/// the file. A name is written as it is, not quoted for its letters outside ASCII. Lines are
/// matched by the histogram algorithm, as nit's own patches are ([`crate::patch`]).
pub(crate) const PATCH: [&str; 21] = [
    "-c",
    "core.quotePath=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.srcPrefix=a/",
    "-c",
    "diff.dstPrefix=b/",
    "-c",
    "diff.relative=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.submodule=short",
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--histogram",
];

/// Each path's attributes of `asked` that .gitattributes sets, from `git check-attr -z --stdin`.
pub(crate) async fn check_attr(
    root: &Path,
    paths: &[String],
    asked: &[&str],
) -> AHashMap<String, AHashMap<String, String>> {
    let mut attrs: AHashMap<String, AHashMap<String, String>> = AHashMap::new();
    let input = paths.join("\0") + "\0";
    let args = ["check-attr", "-z", "--stdin"].iter().chain(asked);
    let Some(out) = with_input(root, args, input.as_bytes()).await else {
        return attrs;
    };
    // path, attribute, value, NUL-separated.
    let text = String::from_utf8_lossy(&out);
    let fields: Vec<&str> = text.split('\0').collect();
    for f in fields.as_chunks::<3>().0 {
        if f[2] != "unspecified" {
            attrs
                .entry(f[0].to_owned())
                .or_default()
                .insert(f[1].to_owned(), f[2].to_owned());
        }
    }
    attrs
}

/// `path` resolved against `root` without touching the disk, as Node's `path.resolve` does.
fn resolve(root: &Path, path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in root.join(path).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The real path of `p`, following symlinks through its nearest existing ancestor (new files
/// don't exist yet).
#[must_use]
pub fn real_of(p: &Path) -> PathBuf {
    for dir in p.ancestors() {
        if let Ok(real) = std::fs::canonicalize(dir) {
            return match p.strip_prefix(dir) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    p.to_owned()
}

/// A path inside the repo, not the repo itself, judged as written.
fn in_repo(root: &Path, path: &str) -> anyhow::Result<PathBuf> {
    let full = resolve(root, path);
    match full.strip_prefix(resolve(root, "")) {
        Ok(rel) if !rel.as_os_str().is_empty() => Ok(full),
        _ => anyhow::bail!("path outside repo: {path}"),
    }
}

/// `path` inside the repository, refusing anything that leaves it, symlinks included.
///
/// # Errors
/// When the path escapes the repository.
pub fn safe_path(root: &Path, path: &str) -> anyhow::Result<PathBuf> {
    let full = in_repo(root, path)?;
    if !real_of(&full).starts_with(real_of(&resolve(root, ""))) {
        anyhow::bail!("path outside repo: {path}");
    }
    Ok(full)
}

/// Reads at a full sha (a commit's files never change), kept by how much text they hold: a big
/// review's old sides added up to hundreds of MB.
const MAX_AT_REF_CHARS: u64 = 16_000_000;
static AT_REF: LazyLock<moka::future::Cache<String, Option<String>>> = LazyLock::new(|| {
    moka::future::Cache::builder()
        .max_capacity(MAX_AT_REF_CHARS)
        // A missing file still weighs its key, so misses cannot pile up unbounded.
        .weigher(|key: &String, text: &Option<String>| {
            u32::try_from(key.len() + text.as_ref().map_or(0, String::len)).unwrap_or(u32::MAX)
        })
        .build()
});
static FULL_SHA: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new("^[0-9a-f]{40}([0-9a-f]{24})?$").unwrap_or_else(|_| unreachable!())
});

/// Drops the file texts read at commits kept in memory, for memory pressure.
pub fn clear_cache() {
    AT_REF.invalidate_all();
}

/// The dated files among `added` (a migration's `20261117234701_…`) that are older than the
/// newest dated file in their folder on `base`: `(added, newest)`. Whatever runs a folder's files
/// in name order runs such a file out of order, or never where it already ran the newer one.
pub async fn backdated(root: &Path, base: &str, added: &[String]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for path in added {
        // Only what runs in name order: a migration (in a migrations or migrate folder, or SQL).
        // A dated note or plan elsewhere sorts by date too, and running out of order means
        // nothing for it.
        let lower = path.to_ascii_lowercase();
        let sql = Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sql"));
        if !(lower.contains("migrat") || sql) {
            continue;
        }
        let Some(stamp) = nit_core::stamp(path) else {
            continue;
        };
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let mut args = vec!["ls-tree", "--name-only", base];
        let inside = format!("{folder}/");
        if !folder.is_empty() {
            args.extend(["--", &inside]);
        }
        let listed = out(root, &args).await;
        let newest = listed
            .lines()
            .filter_map(|p| Some((nit_core::stamp(p)?, p)))
            .max();
        if let Some((_, file)) = newest.filter(|(newer, _)| *newer > stamp) {
            found.push((path.clone(), file.to_owned()));
        }
    }
    found
}

/// # Errors
/// When the path is not safe.
pub async fn read_at_ref(root: &Path, git_ref: &str, path: &str) -> anyhow::Result<Option<String>> {
    in_repo(root, path)?;
    let read = async {
        bytes_at(root, git_ref, path)
            .await
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    // At a full sha (the session's merge base) the answer is kept, and asked for once.
    if FULL_SHA.is_match(git_ref) {
        let key = format!("{}\0{git_ref}\0{path}", root.display());
        return Ok(AT_REF.get_with(key, read).await);
    }
    Ok(read.await)
}

/// The blob at `<git_ref>:<path>`, as `git show` prints it; `None` when it isn't a file there.
async fn bytes_at(root: &Path, git_ref: &str, path: &str) -> Option<Vec<u8>> {
    let (root, spec) = (root.to_owned(), format!("{git_ref}:{path}"));
    tokio::task::spawn_blocking(move || blob(&root, &spec))
        .await
        .ok()
        .flatten()
}

/// The bytes `spec` (`<commit>:<path>`) names, when it names a file.
#[must_use]
pub fn blob(root: &Path, spec: &str) -> Option<Vec<u8>> {
    with_repo(root, |r| {
        let object = r.rev_parse_single(spec).ok()?.object().ok()?;
        (object.kind == gix::object::Kind::Blob).then(|| object.detach().data)
    })
}

/// The file the object `id` (full hex) is.
#[must_use]
pub(crate) fn blob_by_id(root: &Path, id: &str) -> Option<Vec<u8>> {
    let id = gix::ObjectId::from_hex(id.as_bytes()).ok()?;
    with_repo(root, |r| {
        let object = r.find_object(id).ok()?;
        (object.kind == gix::object::Kind::Blob).then(|| object.detach().data)
    })
}

/// What a thread's kept repository holds of delta bases at most: git keeps 96 MiB in its one
/// thread; a source file's bases are a few KiB, and each reading thread has its own.
const DELTA_BASES: usize = 8 * 1024 * 1024;

/// The repositories kept open: nit runs in the background across every review opened.
const REPOSITORIES_OPEN: usize = 8;

/// The repository at `root`, opened once for every thread: they share its packs, which a large
/// repository maps by the gigabyte, and the indexes loaded of them.
fn shared_repo(root: &Path) -> Option<gix::Repository> {
    static OPENED: LazyLock<std::sync::Mutex<Recent<PathBuf, gix::ThreadSafeRepository>>> =
        LazyLock::new(|| std::sync::Mutex::new(Recent::new(REPOSITORIES_OPEN)));
    if let Some(r) = lock(&OPENED).get(root) {
        return Some(r.to_thread_local());
    }
    // Opened with nothing locked: opening reads the repository's config and packs.
    let r = repo(root)?;
    let sync = r.clone().into_sync();
    let mut opened = lock(&OPENED);
    // Another thread opened it meanwhile: theirs is kept, so every thread shares one set of packs.
    if let Some(theirs) = opened.get(root) {
        return Some(theirs.to_thread_local());
    }
    opened.insert(root.to_owned(), sync);
    Some(r)
}

/// `read` with the repository at `root`. A thread keeps the one it opened, on packs all threads
/// share ([`shared_repo`]); its own cache of delta bases is the thread's. gix looks for new
/// packs when an object isn't in the ones it has.
pub(crate) fn with_repo<T>(
    root: &Path,
    read: impl FnOnce(&gix::Repository) -> Option<T>,
) -> Option<T> {
    thread_local! {
        static OPEN: std::cell::RefCell<Option<(PathBuf, gix::Repository)>> = const { std::cell::RefCell::new(None) };
    }
    OPEN.with_borrow_mut(|open| {
        if open.as_ref().is_none_or(|(at, _)| at != root) {
            let mut r = shared_repo(root)?;
            // The bases of delta chains, as git keeps them: without them every file read
            // inflates its chain from the start (most of 4 s for 100,000 files).
            r.objects.set_pack_cache(|| {
                Box::new(gix::odb::pack::cache::lru::MemoryCappedHashmap::new(
                    DELTA_BASES,
                ))
            });
            *open = Some((root.to_owned(), r));
        }
        read(&open.as_ref()?.1)
    })
}

/// A file's bytes at `git_ref` (an image, say), or `None` when it isn't there or the path isn't
/// safe.
pub async fn bytes_at_ref(root: &Path, git_ref: &str, path: &str) -> Option<Vec<u8>> {
    in_repo(root, path).ok()?;
    bytes_at(root, git_ref, path).await
}

/// The file in the working tree, or `None` when it is missing or not safe.
pub async fn read_working(root: &Path, path: &str) -> Option<String> {
    let bytes = tokio::fs::read(safe_path(root, path).ok()?).await.ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Writes `file` whole: under another name beside it first, then renamed over it, so a reader
/// never sees half a file and a write that fails leaves the file as it was. It keeps the
/// file's permissions, and a link is written through to the file it names.
///
/// # Errors
/// When the folder can't be made or the file written.
pub async fn write_file(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // A name of each write's own: two writes of one file in this process never share it.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    // A link stays a link: the file it names is the one replaced.
    let real = tokio::fs::canonicalize(file).await;
    let file = real.as_deref().unwrap_or(file);
    let write = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(format!(".nit-{}-{write}", std::process::id()));
    let temporary = file.with_file_name(name);
    let written = async {
        tokio::fs::write(&temporary, bytes).await?;
        if let Ok(meta) = tokio::fs::metadata(file).await {
            let _ = tokio::fs::set_permissions(&temporary, meta.permissions()).await;
        }
        tokio::fs::rename(&temporary, file).await
    }
    .await;
    if written.is_err() {
        // Nothing of nit's is left beside the file.
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    written
}

/// `git ls-files`.
pub async fn ls_files(root: &Path) -> Vec<String> {
    // NUL between names: a line each would come quoted for any letter outside ASCII.
    out(root, ["ls-files", "-z"])
        .await
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect()
}

/// One commit, as a list of them shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub email: String,
    /// When it was made, in milliseconds.
    pub at: i64,
    /// The commits it was made on: two or more for a merge.
    pub parents: Vec<String>,
    /// The branches and tags that point at it.
    pub refs: Vec<Ref>,
    /// What its message says after the subject.
    pub body: String,
}

/// What a commit changed: its files, and the lines added and removed in all; none for a merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct CommitSize {
    pub add: u32,
    pub del: u32,
    pub files: Vec<CommitFile>,
}

/// A branch or a tag, by the name people call it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "CommitRef")
)]
pub struct Ref {
    pub name: String,
    pub at: RefAt,
}

/// Where a name is kept: a branch here, one on a remote, or a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum RefAt {
    Here,
    Remote,
    Tag,
}

/// The names in a `%D` written with `--decorate=full`: "HEAD -> refs/heads/x, tag: refs/tags/v1".
/// Refs of other kinds (a stash, nit's own) are left out, and so is a remote's HEAD.
fn refs(decoration: &str) -> Vec<Ref> {
    decoration
        .split(", ")
        .filter_map(|d| {
            let full = d.rsplit(' ').next()?;
            let (name, at) = if let Some(name) = full.strip_prefix("refs/heads/") {
                (name, RefAt::Here)
            } else if let Some(name) = full.strip_prefix("refs/tags/") {
                (name, RefAt::Tag)
            } else {
                let name = full.strip_prefix("refs/remotes/")?;
                (Some(name).filter(|n| !n.ends_with("/HEAD"))?, RefAt::Remote)
            };
            Some(Ref {
                name: name.to_owned(),
                at,
            })
        })
        .collect()
}

/// A file a commit changed, under the name the commit left it with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct CommitFile {
    pub path: String,
    pub add: u32,
    pub del: u32,
}

/// The newest `limit` commits of `range` (`main..HEAD`, `HEAD`), newest first, and none before a
/// commit made on it. What each changed is asked apart ([`commit_sizes`]): git diffs every commit
/// for it, 1.1 s for 50 of a large repository's against 0.05 s for the list.
pub async fn commits(root: &Path, range: &str, limit: usize) -> Vec<Commit> {
    let limit = format!("--max-count={limit}");
    let log = [
        "log",
        "--date-order",
        "--decorate=full",
        "--format=%x1e%H%x1f%s%x1f%an%x1f%ae%x1f%P%x1f%D%x1f%ct%x1f%b%x1f",
        &limit,
        range,
        "--",
    ];
    out(root, log)
        .await
        .split('\u{1e}')
        .filter_map(|commit| {
            let mut parts = commit.split('\u{1f}');
            let (sha, subject, author) = (parts.next()?, parts.next()?, parts.next()?);
            let (email, parents, decoration) = (parts.next()?, parts.next()?, parts.next()?);
            let at = parts.next()?.trim().parse::<i64>().ok()? * 1000;
            let body = parts.next()?.trim().to_owned();
            Some(Commit {
                sha: sha.to_owned(),
                subject: subject.to_owned(),
                author: author.to_owned(),
                email: email.to_owned(),
                at,
                parents: parents.split_whitespace().map(str::to_owned).collect(),
                refs: refs(decoration),
                body,
            })
        })
        .collect()
}

/// One commit by its sha, and what it changed; `None` when there's no such commit here.
pub async fn commit_info(root: &Path, rev: &str) -> Option<(Commit, CommitSize)> {
    if !(7..=64).contains(&rev.len()) || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let full = out(
        root,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .await;
    let full = full.trim();
    if full.is_empty() {
        return None;
    }
    let commit = commits(root, full, 1).await.into_iter().next()?;
    let mut sizes = commit_sizes(root, std::slice::from_ref(&commit.sha)).await;
    let size = sizes.remove(&commit.sha).unwrap_or_default();
    Some((commit, size))
}

/// The commits one run of git is given to diff, at least: starting git costs 10 ms.
const SIZED_AT_ONCE: usize = 4;

/// What each of these commits changed, by its id. They are dealt out to a git per core.
pub async fn commit_sizes(root: &Path, shas: &[String]) -> HashMap<String, CommitSize> {
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let runs = shas.len().div_ceil(SIZED_AT_ONCE).min(cores);
    let hands = (0..runs).map(|hand| {
        let dealt = shas.iter().skip(hand).step_by(runs).map(String::as_str);
        let log = ["log", "--no-walk=unsorted", "--numstat", "-z"];
        let args: Vec<&str> = log
            .into_iter()
            .chain(["--format=%x1e%H%x1f"])
            .chain(dealt)
            .chain(["--"])
            .collect();
        async move { out(root, args).await }
    });
    futures_util::future::join_all(hands)
        .await
        .iter()
        .flat_map(|said| said.split('\u{1e}'))
        .filter_map(|commit| {
            let (sha, stat) = commit.split_once('\u{1f}')?;
            let files = commit_files(stat);
            let size = CommitSize {
                add: files.iter().map(|f| f.add).sum(),
                del: files.iter().map(|f| f.del).sum(),
                files,
            };
            Some((sha.to_owned(), size))
        })
        .collect()
}

/// The files of a `--numstat -z`: "12\t1\tpath\0", and "12\t1\t\0old\0new\0" for a renamed one. A
/// binary file counts no lines ("-").
fn commit_files(stat: &str) -> Vec<CommitFile> {
    let mut fields = stat.split('\0');
    let mut files = Vec::new();
    while let Some(field) = fields.next() {
        let mut counts = field.trim_start_matches('\n').splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (counts.next(), counts.next(), counts.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            fields.nth(1).unwrap_or_default()
        } else {
            path
        };
        files.push(CommitFile {
            path: path.to_owned(),
            add: add.parse().unwrap_or(0),
            del: del.parse().unwrap_or(0),
        });
    }
    files
}

/// What one commit changed, against the commit it was made on, as a patch. `sha` is hex.
pub async fn commit_patch(root: &Path, sha: &str) -> String {
    let patch = async |from: &str| stdout(root, PATCH.into_iter().chain(["-M", from, sha])).await;
    let mut printed = patch(&format!("{sha}^")).await;
    if printed.is_none() {
        // The first commit of all: made on nothing.
        let nothing = out(root, ["hash-object", "-t", "tree", "/dev/null"]).await;
        printed = patch(&nothing).await;
    }
    printed.map_or_default(|p| String::from_utf8_lossy(&p).into_owned())
}

/// The commit that last changed each line of a file, as the checkout has it.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Blame {
    pub commits: Vec<Blamed>,
    /// For each line, its place in `commits`; none for a line that isn't committed.
    pub lines: Vec<Option<usize>>,
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Blamed {
    pub sha: String,
    pub subject: String,
    pub author: String,
    /// When it was made, in milliseconds.
    pub at: i64,
}

pub async fn blame(root: &Path, path: &str) -> Blame {
    let printed = run(root, ["blame", "--porcelain", "--", path]).await;
    printed.map_or_default(|o| blamed(&String::from_utf8_lossy(&o.stdout)))
}

/// `git blame --porcelain`: each line is "<sha> <old line> <line>", then, the first time a commit
/// comes up, a line for each thing known of it, then a tab and the line's own text.
fn blamed(porcelain: &str) -> Blame {
    let mut blame = Blame::default();
    let mut places: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut at = None;
    for line in porcelain.lines() {
        if line.starts_with('\t') {
            blame.lines.push(at.take());
            continue;
        }
        let (key, said) = line.split_once(' ').unwrap_or((line, ""));
        if key.len() >= 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            at = (!key.bytes().all(|b| b == b'0')).then(|| {
                *places.entry(key).or_insert_with(|| {
                    blame.commits.push(Blamed {
                        sha: key.to_owned(),
                        ..Blamed::default()
                    });
                    blame.commits.len() - 1
                })
            });
            continue;
        }
        let Some(commit) = at.and_then(|i| blame.commits.get_mut(i)) else {
            continue;
        };
        match key {
            "author" => said.clone_into(&mut commit.author),
            "summary" => said.clone_into(&mut commit.subject),
            "committer-time" => commit.at = said.parse::<i64>().unwrap_or(0) * 1000,
            _ => {}
        }
    }
    blame
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[tokio::test]
    async fn a_merge_names_both_the_commits_it_joins_and_a_commit_the_names_on_it() {
        let dir = repo();
        let d = dir.path();
        git(d, &["checkout", "-q", "-b", "side"]);
        std::fs::write(d.join("side.txt"), "s\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "side"]);
        git(d, &["checkout", "-q", "main"]);
        git(d, &["merge", "-q", "--no-ff", "-m", "joined", "side"]);
        git(d, &["tag", "v1"]);
        git(d, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(d, &["update-ref", "refs/nit/kept", "HEAD"]);
        let said = commits(d, "HEAD", 5).await;
        let tip = |r: &str| git(d, &["rev-parse", r]).trim().to_owned();
        assert_eq!(said[0].parents, [tip("main^1"), tip("side")]);
        let named =
            |c: &Commit| -> Vec<_> { c.refs.iter().map(|r| (r.name.clone(), r.at)).collect() };
        let mut on_tip = named(&said[0]);
        on_tip.sort_by_key(|(name, _)| name.clone());
        assert_eq!(
            on_tip,
            [
                ("main".to_owned(), RefAt::Here),
                ("origin/main".to_owned(), RefAt::Remote),
                ("v1".to_owned(), RefAt::Tag),
            ]
        );
        assert_eq!(named(&said[1]), [("side".to_owned(), RefAt::Here)]);
        assert_eq!(said[1].email, "t@t");
    }

    #[tokio::test]
    async fn a_commits_patch_is_what_it_changed_alone_the_first_ones_too() {
        let dir = repo();
        let d = dir.path();
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        git(d, &["commit", "-qam", "second"]);
        let sha = |r: &str| git(d, &["rev-parse", r]).trim().to_owned();
        let second = commit_patch(d, &sha("HEAD")).await;
        assert!(second.contains("-one\n+two"), "{second}");
        let first = commit_patch(d, &sha("HEAD^")).await;
        assert!(
            first.contains("new file mode") && first.contains("+one"),
            "{first}"
        );
        let (info, size) = commit_info(d, &sha("HEAD")).await.unwrap();
        assert_eq!(
            (info.subject.as_str(), size.add, size.del),
            ("second", 1, 1)
        );
        assert!(commit_info(d, "deadbeef").await.is_none());
    }

    #[tokio::test]
    async fn blame_says_who_last_changed_each_line_and_nothing_of_one_not_committed() {
        let dir = repo();
        let d = dir.path();
        std::fs::write(d.join("a.txt"), "one\ntwo\n").unwrap();
        git(d, &["commit", "-qam", "adds two"]);
        std::fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let said = blame(d, "a.txt").await;
        let of = |line: usize| said.lines[line].map(|i| said.commits[i].subject.as_str());
        assert_eq!(
            [of(0), of(1), of(2)],
            [Some("init"), Some("adds two"), None]
        );
        assert_eq!(said.commits[0].author, "t");
        assert!(said.commits[0].at > 0);
        assert_eq!(blame(d, "gone.txt").await, Blame::default());
    }

    #[tokio::test]
    async fn commits_come_newest_first_with_the_lines_each_changed() {
        let dir = repo();
        let d = dir.path();
        std::fs::write(d.join("f.txt"), "a\nb\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "two lines, one comma"]);
        std::fs::write(d.join("f.txt"), "a\nc\nd\n").unwrap();
        git(d, &["commit", "-qam", "one changed, one new"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "nothing"]);
        let listed = commits(d, "HEAD", 3).await;
        let shas: Vec<_> = listed.iter().map(|c| c.sha.clone()).collect();
        let sizes = commit_sizes(d, &shas).await;
        let said: Vec<_> = listed
            .into_iter()
            .map(|c| (c.subject, sizes[&c.sha].add, sizes[&c.sha].del))
            .collect();
        assert_eq!(
            said,
            [
                ("nothing".to_owned(), 0, 0),
                ("one changed, one new".to_owned(), 2, 1),
                ("two lines, one comma".to_owned(), 2, 0),
            ]
        );
    }

    #[tokio::test]
    async fn a_commit_says_which_files_it_changed_and_what_its_message_goes_on_to_say() {
        let dir = repo();
        let d = dir.path();
        std::fs::write(d.join("a b.txt"), "1\n2\n3\n4\n5\n").unwrap();
        std::fs::write(d.join("bin"), [0u8, 159, 146, 150]).unwrap();
        git(d, &["add", "."]);
        git(
            d,
            &["commit", "-q", "-m", "Two files", "-m", "Why.\n\n- one"],
        );
        git(d, &["mv", "a b.txt", "c.txt"]);
        std::fs::write(d.join("c.txt"), "1\n2\n3\n4\n5\n6\n").unwrap();
        git(d, &["commit", "-qam", "Renamed"]);
        let file = |path: &str, add, del| CommitFile {
            path: path.to_owned(),
            add,
            del,
        };
        let said = commits(d, "HEAD", 2).await;
        let sizes = commit_sizes(d, &[said[0].sha.clone(), said[1].sha.clone()]).await;
        let files = |i: usize| &sizes[&said[i].sha].files;
        assert_eq!(*files(0), [file("c.txt", 1, 0)]);
        assert_eq!(said[0].body, "");
        assert_eq!(*files(1), [file("a b.txt", 5, 0), file("bin", 0, 0)]);
        assert_eq!(said[1].body, "Why.\n\n- one");
    }

    #[tokio::test]
    async fn a_line_is_followed_through_the_lines_added_and_taken_above_it() {
        let dir = repo();
        let d = dir.path();
        let lines: Vec<String> = (1..=20).map(|i| format!("l{i}")).collect();
        std::fs::write(d.join("f.txt"), lines.join("\n") + "\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "f"]);
        let head = git(d, &["rev-parse", "HEAD"]);
        // Three new lines after l2, l5 changed, l10 and l11 gone.
        let mut text: Vec<String> = (1..=20).map(|i| format!("l{i}")).collect();
        text[4] = "five".into();
        text.drain(9..11);
        for (i, new) in ["a", "b", "c"].iter().enumerate() {
            text.insert(2 + i, (*new).into());
        }
        std::fs::write(d.join("f.txt"), text.join("\n") + "\n").unwrap();
        let changes = changes_since(d, head.trim(), "f.txt").await.unwrap();
        let at = |line| follow_line(line, &changes);
        assert_eq!(at(1), Some(1));
        assert_eq!(at(3), Some(6));
        assert_eq!(at(5), None);
        assert_eq!(at(9), Some(12));
        assert_eq!(at(10), None);
        assert_eq!(at(12), Some(13));
        assert_eq!(at(20), Some(21));
        // And back.
        let back = |line| line_before(line, &changes);
        assert_eq!(back(6), Some(3));
        assert_eq!(back(3), None);
        assert_eq!(back(8), None);
        assert_eq!(back(13), Some(12));
        assert_eq!(back(21), Some(20));
        assert_eq!(hunk_header("@@ -0,0 +1,3 @@"), Some(((0, 0), (1, 3))));
        assert_eq!(follow_line(1, &vec![((0, 0), (1, 3))]), Some(4));
    }

    /// A throwaway repo with one commit on main.
    pub(crate) fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "init"]);
        dir
    }

    fn run_git(dir: &Path, args: &[&str]) -> std::process::Output {
        std::process::Command::new("git")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
    }

    /// git in `dir`, unsigned, with a name: whether it succeeded, for a step that may fail.
    pub(crate) fn git_succeeds(dir: &Path, args: &[&str]) -> bool {
        run_git(dir, args).status.success()
    }

    /// git in `dir`, unsigned, with a name, failing loudly: what it printed.
    pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
        let o = run_git(dir, args);
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }

    #[tokio::test]
    async fn git_never_asks_a_question_on_a_terminal_nobody_is_at() {
        let dir = repo();
        let said = out(
            dir.path(),
            ["-c", "alias.asks=!echo $GIT_TERMINAL_PROMPT", "asks"],
        )
        .await;
        assert_eq!(said, "0");
    }

    #[test]
    fn git_runs_on_its_own_folder_without_optional_locks() {
        let cmd = command(Path::new("."));
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        for var in LOCATION_VARS {
            assert!(envs.contains(&(OsStr::new(var), None)), "{var}");
        }
        assert!(envs.contains(&(OsStr::new("GIT_OPTIONAL_LOCKS"), Some(OsStr::new("0")))));
    }

    #[test]
    fn parse_remote_reads_every_origin_form_git_accepts() {
        let want = Some(Remote {
            host: "github.com".into(),
            owner: "acme".into(),
            name: "shop".into(),
        });
        assert_eq!(
            parse_remote("ssh://git@ssh.github.com:443/acme/shop.git"),
            want
        );
        assert_eq!(parse_remote("git@github.com:acme/shop.git"), want);
        assert_eq!(parse_remote("https://github.com/acme/shop"), want);
        assert_eq!(parse_remote("https://github.com/acme/shop.git/"), want);
        assert_eq!(parse_remote("git+https://github.com/acme/shop.git"), want);
        assert_eq!(
            parse_remote("ssh://git@ghe.example.com:2222/team/tool.git"),
            Some(Remote {
                host: "ghe.example.com".into(),
                owner: "team".into(),
                name: "tool".into()
            })
        );
        assert_eq!(parse_remote("not a remote"), None);
        assert_eq!(parse_remote(""), None);
    }

    #[tokio::test]
    async fn the_branches_to_compare_with_leave_out_the_one_checked_out() {
        let dir = repo();
        let root = dir.path();
        git(root, &["branch", "feature/a"]);
        git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(
            root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let found = branches(root).await;
        let mut names: Vec<_> = found.iter().map(|b| b.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["feature/a", "origin/main"]);
        let subject = git(root, &["log", "-1", "--format=%s"]);
        assert!(
            found
                .iter()
                .all(|b| b.subject == subject.trim() && b.at > 0),
            "each with its last commit: {found:?}"
        );
        assert!(
            found.iter().all(|b| b.merged),
            "both are where main is: {found:?}"
        );
        git(root, &["checkout", "-q", "feature/a"]);
        std::fs::write(root.join("new.txt"), "new").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "Ahead"]);
        git(root, &["checkout", "-q", "main"]);
        let ahead = branches(root).await;
        let ahead = ahead.iter().find(|b| b.name == "feature/a").unwrap();
        assert_eq!((ahead.subject.as_str(), ahead.merged), ("Ahead", false));
    }

    #[tokio::test]
    async fn repo_root_is_the_repository_folder() {
        let dir = repo();
        let root = repo_root(dir.path()).await.unwrap();
        assert_eq!(
            std::fs::canonicalize(&root).unwrap(),
            std::fs::canonicalize(dir.path()).unwrap()
        );
    }

    #[tokio::test]
    async fn resolve_base_names_the_default_branch_or_one_it_knows() {
        let dir = repo();
        let root = repo_root(dir.path()).await.unwrap();
        assert_eq!(resolve_base(&root, None).await.unwrap(), "main");
        assert_eq!(resolve_base(&root, Some("main")).await.unwrap(), "main");
        let e = resolve_base(&root, Some("nope")).await.unwrap_err();
        assert_eq!(e.to_string(), "There's no branch or commit called nope");
        // Never an option of git's.
        assert!(resolve_base(&root, Some("--all")).await.is_err());
    }

    #[tokio::test]
    async fn current_branch_names_the_branch_or_the_detached_commit() {
        let dir = repo();
        let root = repo_root(dir.path()).await.unwrap();
        assert_eq!(current_branch(&root).await, "main");
        git(&root, &["checkout", "-q", "--detach"]);
        assert_eq!(
            current_branch(&root).await,
            git(&root, &["rev-parse", "--short", "HEAD"]).trim()
        );
    }

    #[tokio::test]
    async fn merge_base_finds_the_common_commit_or_none() {
        let dir = repo();
        let root = repo_root(dir.path()).await.unwrap();
        let head = git(&root, &["rev-parse", "HEAD"]);
        assert_eq!(
            merge_base(&root, "main").await.as_deref(),
            Some(head.trim())
        );
        assert_eq!(merge_base(&root, "nope").await, None);
    }

    #[tokio::test]
    async fn project_id_hashes_the_origin_or_the_first_commit() {
        let dir = repo();
        let root = repo_root(dir.path()).await.unwrap();
        let head = git(&root, &["rev-parse", "HEAD"]);
        let id = project_id(&root).await;
        assert_eq!(
            id,
            format!("{:x}", Sha1::digest(head.trim()))
                .get(..16)
                .unwrap()
        );
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:Acme/Shop.git"],
        );
        assert_eq!(
            project_id(&root).await,
            format!("{:x}", Sha1::digest("github.com/acme/shop"))[..16]
        );
    }

    #[tokio::test]
    async fn the_files_unlike_a_commit_are_the_edited_removed_and_untracked_ones() {
        let dir = repo();
        let d = dir.path();
        for name in [
            "same.ts",
            "edited.ts",
            "naïve.ts",
            "gone.ts",
            "untracked.ts",
        ] {
            std::fs::write(d.join(name), "one\n").unwrap();
        }
        git(d, &["add", "."]);
        git(d, &["commit", "-q", "-m", "a"]);
        let head = head(d).await;
        assert_eq!(unlike(d, &head).await, Some(HashSet::new()));
        std::fs::write(d.join("edited.ts"), "two\n").unwrap();
        std::fs::write(d.join("naïve.ts"), "two\n").unwrap();
        std::fs::remove_file(d.join("gone.ts")).unwrap();
        git(d, &["rm", "-q", "--cached", "untracked.ts"]);
        let unlike_now = unlike(d, &head).await.unwrap();
        let mut names: Vec<&str> = unlike_now.iter().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["edited.ts", "gone.ts", "naïve.ts", "untracked.ts"]);
        // A commit this clone doesn't have says nothing, rather than that nothing differs.
        assert_eq!(unlike(d, &"0".repeat(40)).await, None);
    }

    #[tokio::test]
    async fn paths_stay_inside_the_repo() {
        let dir = repo();
        let root = dir.path();
        assert!(safe_path(root, "a.txt").is_ok());
        assert!(safe_path(root, "new/dir/file.txt").is_ok());
        assert!(safe_path(root, "../x").is_err());
        assert!(safe_path(root, "").is_err());
        assert!(safe_path(root, "/etc/passwd").is_err());
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        assert!(safe_path(root, "link/secret").is_err());
        assert_eq!(read_working(root, "a.txt").await.as_deref(), Some("one\n"));
        assert_eq!(read_working(root, "missing.txt").await, None);
        assert_eq!(read_working(root, "../a.txt").await, None);

        std::fs::write(root.join("a.txt"), "changed\n").unwrap();
        let head = git(root, &["rev-parse", "HEAD"]);
        for _ in 0..2 {
            assert_eq!(
                read_at_ref(root, head.trim(), "a.txt")
                    .await
                    .unwrap()
                    .as_deref(),
                Some("one\n")
            );
        }
        assert_eq!(read_at_ref(root, "main", "gone.txt").await.unwrap(), None);
        assert!(read_at_ref(root, "main", "../a.txt").await.is_err());
        assert_eq!(
            bytes_at_ref(root, "main", "a.txt").await.as_deref(),
            Some(&b"one\n"[..])
        );
        assert_eq!(ls_files(root).await, ["a.txt"]);
    }

    /// What the git program says, for comparing: stdout, or `None` when it fails.
    fn by_git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
        let o = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        o.status.success().then_some(o.stdout)
    }

    fn trimmed(b: Option<Vec<u8>>) -> Option<String> {
        b.map(|b| String::from_utf8_lossy(&b).trim().to_owned())
    }

    /// gix's reads give what git gives, in each shape a repository can be in.
    async fn same_as_git(d: &Path) {
        let head = trimmed(by_git(d, &["rev-parse", "HEAD"])).unwrap();
        assert_eq!(super::head(d).await, head, "HEAD");
        for spec in [
            "HEAD:a.txt",
            "main:a.txt",
            "main:dir/b.txt",
            "HEAD~1:a.txt",
            "main:gone.txt",
            "main:dir",
            &format!("{head}:a.txt"),
        ] {
            assert_eq!(
                blob(d, spec),
                by_git(d, &["show", spec]).filter(|_| !spec.ends_with(":dir")),
                "{spec}"
            );
        }
        assert_eq!(
            remote_url(d, "origin"),
            trimmed(by_git(d, &["remote", "get-url", "origin"])),
            "origin"
        );
        assert_eq!(
            remote_head(d, "origin"),
            trimmed(by_git(
                d,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]
            )),
            "origin/HEAD"
        );
        for path in ["a.txt", "dir/b.txt", "untracked.txt"] {
            assert_eq!(
                tracked(d, path),
                by_git(d, &["ls-files", "--error-unmatch", path]).is_some(),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn in_process_reads_match_git() {
        let dir = repo();
        let d = dir.path();
        std::fs::create_dir(d.join("dir")).unwrap();
        std::fs::write(d.join("dir/b.txt"), "b\n").unwrap();
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        git(d, &["add", "."]);
        git(d, &["commit", "-qm", "two"]);
        std::fs::write(d.join("untracked.txt"), "u\n").unwrap();
        // An origin spelled through insteadOf, and its HEAD pointing at main.
        git(d, &["config", "url.https://github.com/.insteadOf", "gh:"]);
        git(d, &["remote", "add", "origin", "gh:acme/widgets.git"]);
        git(d, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(
            d,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        assert_eq!(
            remote_url(d, "origin").as_deref(),
            Some("https://github.com/acme/widgets.git")
        );
        same_as_git(d).await;
        // Packed refs.
        git(d, &["pack-refs", "--all"]);
        same_as_git(d).await;
        // A detached HEAD.
        git(d, &["checkout", "-q", "--detach", "HEAD~1"]);
        same_as_git(d).await;
        // A linked worktree.
        git(d, &["checkout", "-q", "main"]);
        let wt = tempfile::tempdir().unwrap();
        let w = wt.path().join("w");
        git(
            d,
            &["worktree", "add", "-q", "-b", "other", w.to_str().unwrap()],
        );
        std::fs::write(w.join("a.txt"), "three\n").unwrap();
        git(&w, &["commit", "-qam", "three"]);
        std::fs::write(w.join("untracked.txt"), "u\n").unwrap();
        same_as_git(&w).await;
        // No repository at all.
        let none = tempfile::tempdir().unwrap();
        assert_eq!(super::head(none.path()).await, "");
        assert_eq!(blob(none.path(), "HEAD:a.txt"), None);
    }

    #[tokio::test]
    async fn main_root_of_a_linked_worktree_is_the_main_checkout() {
        let dir = repo();
        let main = dir.path().canonicalize().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let linked = wt.path().join("w");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "other",
                linked.to_str().unwrap(),
            ],
        );
        assert_eq!(
            super::main_root(&linked)
                .await
                .map(|p| p.canonicalize().unwrap()),
            Some(main.clone())
        );
        assert_eq!(
            super::main_root(dir.path())
                .await
                .map(|p| p.canonicalize().unwrap()),
            Some(main)
        );
        let none = tempfile::tempdir().unwrap();
        assert_eq!(super::main_root(none.path()).await, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn writes_of_one_file_at_once_each_land_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.txt");
        let (a, b) = (vec![b'a'; 1 << 20], vec![b'b'; 1 << 20]);
        for _ in 0..20 {
            let (x, y) = tokio::join!(write_file(&file, &a), write_file(&file, &b));
            x.unwrap();
            y.unwrap();
            let got = std::fs::read(&file).unwrap();
            assert!(got == a || got == b, "a mix of both writes");
        }
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "only the file, no temporary beside it");
    }

    #[tokio::test]
    async fn a_dated_file_older_than_its_folders_newest_on_the_base_is_backdated() {
        let dir = repo();
        let root = dir.path();
        std::fs::create_dir_all(root.join("db/migrations")).unwrap();
        for name in ["20261117205342_a.sql", "20261118225421_b.sql"] {
            std::fs::write(root.join("db/migrations").join(name), "select 1;\n").unwrap();
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "migrations"]);
        let added = [
            "db/migrations/20261117234701_late.sql",
            "db/migrations/20261119125737_fine.sql",
            "db/seed.sql",
            "notes/2026-01-01-new-folder.md",
        ]
        .map(String::from);
        assert_eq!(
            backdated(root, "main", &added).await,
            [(
                "db/migrations/20261117234701_late.sql".to_owned(),
                "db/migrations/20261118225421_b.sql".to_owned()
            )]
        );
    }
}
