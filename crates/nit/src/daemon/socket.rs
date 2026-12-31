//! The CLI's socket: one JSON line asked and one answered per connection (`link.rs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::spec::resolve;
use super::Daemon;
use crate::link::{
    About, Changed, Described, Hello, How, Linked, Opened, OpenedReview, Request, ReviewSummary,
    Reviews, Running, Status, Tools, Worktree,
};
use crate::server::AppState;
use crate::this_nit::VERSION;
use crate::this_nit::{address, loopback, review_path};
use nit_ai::jobs;
use nit_app::error::{explained, NitError};
use nit_app::progress::unsaid;
use nit_app::term;
use nit_repo::github::{Cause, State, Unavailable};

pub(super) async fn listen(d: Arc<Daemon>, socket: tokio::net::UnixListener) {
    loop {
        let Ok((stream, _)) = socket.accept().await else {
            continue;
        };
        let d = Arc::clone(&d);
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.is_err() {
                return;
            }
            let request = serde_json::from_str::<Request>(&line);
            let reply = match &request {
                Ok(request) => answer(&d, request).await,
                Err(_) => refused("nit's server didn't understand the request"),
            };
            // The client went away: nobody to tell.
            let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
            if matches!(request, Ok(Request::Stop)) {
                let _ = d.stopping.send(true);
            }
        });
    }
}

/// An error as the client reads it back (`NitError`).
fn error_json(e: &anyhow::Error) -> Value {
    json!(NitError::of(e))
}

/// A request the daemon turns down, in the words the client shows.
fn refused(title: &str) -> Value {
    json!({"error": NitError::new(title, None, None)})
}

async fn answer(d: &Arc<Daemon>, request: &Request) -> Value {
    match request {
        Request::Hello => json!(Hello {
            build: d.build.clone(),
            version: VERSION.to_owned(),
            pid: std::process::id(),
            port: d.port,
            service: d.service(),
        }),
        Request::Open {
            cwd,
            arg,
            pr,
            checkout,
        } => open_for_cli(d, cwd, arg.as_deref(), *pr, checkout.as_deref()).await,
        Request::About { id, behind } => about_for_cli(d, id, behind.as_deref()).await,
        Request::Mcp {
            cwd,
            target,
            base,
            branch,
        } => {
            tools_for_cli(
                d,
                cwd,
                target.as_deref(),
                base.as_deref(),
                branch.as_deref(),
            )
            .await
        }
        Request::Reviews => json!(Reviews {
            reviews: d.open_reviews().iter().map(summary).collect(),
        }),
        Request::Link { to } => json!(Linked { url: d.link(to) }),
        Request::Status => json!(Status {
            reviews: d
                .open_reviews()
                .iter()
                .map(|o| Running {
                    url: format!("{}{}", address(d.port), review_path(&o.spec.id)),
                    opened_at: o.spec.opened_at,
                    review: summary(o),
                })
                .collect(),
            port: d.port,
            pid: std::process::id(),
            service: d.service(),
        }),
        Request::Stop => json!({"ok": true}),
        Request::Debug { on } => {
            d.plugins.set_debug(*on);
            json!({"ok": true})
        }
    }
}

/// A review as the replies name it. Its pull request only when it was opened as one, with the
/// title GitHub gives it.
fn summary(o: &super::Open) -> ReviewSummary {
    let (branch, base) = o.spec.shown();
    ReviewSummary {
        folder: o.spec.root.clone(),
        branch,
        base,
        pr: o.spec.title.as_ref().and(o.spec.pr),
        title: o.spec.title.clone(),
        pages: o.state.sockets.load(std::sync::atomic::Ordering::SeqCst),
    }
}

/// Where `nit mcp` reaches the tools of a review, opened without a page, and what that review
/// is, for the agent. `target` names it as `nit <target>` would (a pull request by number or
/// URL, in its own worktree and brought up to its head when that loses nothing, or a branch);
/// `"open"` is the review a page has open in nit, of `cwd`'s repository first; none is `cwd`'s
/// own branch, compared against `base` and required to have `branch` checked out when given.
async fn tools_for_cli(
    d: &Arc<Daemon>,
    cwd: &Path,
    target: Option<&str>,
    base: Option<&str>,
    branch: Option<&str>,
) -> Value {
    let target = target.filter(|t| !t.trim().is_empty());
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    let branch = branch.map(str::trim).filter(|b| !b.is_empty());
    let opened = async {
        if target == Some("open") {
            if base.is_some() || branch.is_some() {
                return Err(not_a_folder("open", base.is_some(), branch.is_some()));
            }
            return shown_in_a_page(d, cwd).await;
        }
        if let Some(t) = target.filter(|_| base.is_some() || branch.is_some()) {
            return Err(not_a_folder(t, base.is_some(), branch.is_some()));
        }
        let cwd = known_clone(cwd, target)
            .await
            .unwrap_or_else(|| cwd.to_owned());
        let spec = if base.is_some() || branch.is_some() {
            folder_spec(&cwd, base, branch).await?
        } else {
            match target {
                Some(t) if nit_repo::checkout::parse_pr_arg(Some(t)).is_none() => {
                    branch_spec(&cwd, t).await?
                }
                _ => resolve(&cwd, target, None, None, &unsaid).await?,
            }
        };
        d.open(spec).await
    }
    .await;
    match opened {
        Ok(open) => {
            let token = open.state.agent.standing_tools();
            let url = format!(
                "{}{}mcp/{token}",
                loopback(d.port),
                review_path(&open.spec.id)
            );
            json!(Tools {
                url,
                token: token.to_owned(),
                review: described(&open).await,
            })
        }
        Err(e) => json!({"error": error_json(&e)}),
    }
}

/// The refusal when `base` or `branch` is given with a target that isn't a folder.
fn not_a_folder(target: &str, base: bool, branch: bool) -> anyhow::Error {
    let (named, verb) = match (base, branch) {
        (true, true) => ("base and branch", "apply"),
        (true, false) => ("base", "applies"),
        _ => ("branch", "applies"),
    };
    let (what, detail) = if target == "open" {
        (
            "not the review open in a page",
            "The review open in nit keeps its own base and branch.".to_owned(),
        )
    } else {
        (
            "not a branch or pull request",
            format!("{target} names a branch or pull request, which picks its own base."),
        )
    };
    explained(
        format!("{named} {verb} to a folder target, {what}"),
        Some(detail),
        "Name the folder as target, or leave out base and branch.",
    )
}

/// A folder's checked-out branch against `base` (or the default), once `branch` is confirmed as
/// the branch checked out. It never switches branches.
async fn folder_spec(
    cwd: &Path,
    base: Option<&str>,
    branch: Option<&str>,
) -> anyhow::Result<super::spec::Spec> {
    let root = nit_repo::git::repo_root(cwd).await;
    if let (Some(wanted), Some(root)) = (branch, root.as_ref()) {
        let actual = nit_repo::git::current_branch(root).await;
        if actual != wanted {
            return Err(explained(
                "This folder is on another branch",
                Some(format!(
                    "{} is on {actual}, not {wanted}.",
                    term::tilde(root)
                )),
                "Switch branches yourself, then ask again. nit didn't switch it.",
            ));
        }
    }
    let Some(root) = root else {
        return Err(explained(
            "This isn't a git repository",
            Some(format!("{} isn't inside one.", term::tilde(cwd))),
            "Run nit from inside the repository you want to review.",
        ));
    };
    let base = nit_repo::git::resolve_base(&root, base).await?;
    Ok(super::spec::Spec::of(root.clone(), root, base))
}

/// A branch an agent names, reviewed on its own against its base: the folder's own branch where
/// it is that one, else in the worktree that has it, or one nit makes for it as for a pull
/// request. (`nit <branch>` on the command line compares the folder's branch with it instead.)
async fn branch_spec(cwd: &std::path::Path, branch: &str) -> anyhow::Result<super::spec::Spec> {
    let Some(here) = nit_repo::git::repo_root(cwd).await else {
        return resolve(cwd, None, None, None, &unsaid).await;
    };
    if nit_repo::git::current_branch(&here).await == branch {
        return resolve(&here, None, None, None, &unsaid).await;
    }
    let (path, reused) = nit_repo::checkout::checkout_branch(&here, branch).await?;
    let mut spec = resolve(&path, None, None, None, &unsaid).await?;
    spec.clone = here;
    spec.reused = reused;
    Ok(spec)
}

/// For a pull request's URL asked from outside any repository (an app that starts nit mcp
/// nowhere in particular): the clone of that repository nit has reviewed in before.
async fn known_clone(cwd: &std::path::Path, target: Option<&str>) -> Option<PathBuf> {
    if nit_repo::git::repo_root(cwd).await.is_some() {
        return None;
    }
    let pr = nit_repo::checkout::parse_pr_arg(target)?;
    let (owner, name) = (pr.owner?, pr.name?);
    let same = |r: &nit_repo::git::Remote| {
        r.owner.eq_ignore_ascii_case(&owner) && r.name.eq_ignore_ascii_case(&name)
    };
    let mut seen = Vec::new();
    for spec in super::spec::specs() {
        if seen.contains(&spec.clone) || !spec.clone.is_dir() {
            continue;
        }
        seen.push(spec.clone.clone());
        if nit_repo::git::origin(&spec.clone)
            .await
            .is_some_and(|r| same(&r))
        {
            return Some(spec.clone);
        }
    }
    None
}

/// The review a page has open in nit: of `cwd`'s repository when one is, the one used last.
async fn shown_in_a_page(d: &Arc<Daemon>, cwd: &std::path::Path) -> anyhow::Result<super::Open> {
    let here = nit_repo::git::repo_root(cwd).await;
    let shown = d
        .open_reviews()
        .into_iter()
        .filter(|o| o.state.sockets.load(std::sync::atomic::Ordering::SeqCst) > 0);
    let last_used = |o: &super::Open| *nit_app::sync::lock(&o.state.last_used);
    shown
        .max_by_key(|o| (Some(&o.spec.clone) == here.as_ref(), last_used(o)))
        .ok_or_else(|| {
            explained(
                "No review is open in nit",
                Some("No page of nit shows a review right now.".into()),
                "Open one in nit, or name a pull request or branch.",
            )
        })
}

/// A review as an agent is told of it: where, what, how big, and anything to know first.
async fn described(open: &super::Open) -> Described {
    let s = &open.state;
    let files = s.files(false).await;
    // The pull request as GitHub has it for the branch the folder is on now (never one a saved
    // review remembers), with its description for an agent to check the change against.
    let github = s.github.current(false).await;
    let ready = github.ready();
    Described {
        summary: ReviewSummary {
            folder: s.root.clone(),
            pr: ready.map(|r| r.pr.number),
            title: ready.map(|r| r.pr.title.clone()),
            ..summary(open)
        },
        description: ready.map(|r| r.body.clone()),
        files: s.changed_paths().await.len(),
        changed: dated(s, changed_files(&files)).await,
        behind: open.spec.behind.clone(),
        worktree: reused(open).await,
    }
}

/// Each changed file, from the review's file list: its header says what happened to it.
fn changed_files(files: &nit_repo::review_patch::ReviewPatch) -> Vec<Changed> {
    use nit_code::patch::{parse, Kind};
    files
        .files()
        .iter()
        .filter_map(|piece| Some((piece, parse(piece.head()).pop()?)))
        .map(|(piece, f)| Changed {
            path: f.name,
            from: f.prev_name,
            add: piece.add(),
            del: piece.del(),
            how: match f.kind {
                Kind::New => How::New,
                Kind::Deleted => How::Deleted,
                Kind::RenamePure | Kind::RenameChanged => How::Renamed,
                Kind::Change => How::Changed,
            },
            before: None,
        })
        .collect()
}

/// For a pull request in a worktree that already had its branch (not one nit made): how many
/// files it holds uncommitted and untracked.
async fn reused(open: &super::Open) -> Option<Worktree> {
    if !open.spec.reused {
        return None;
    }
    let status = nit_repo::git::out(&open.state.root, ["status", "--porcelain"]).await;
    let untracked = status.lines().filter(|l| l.starts_with("??")).count();
    let uncommitted = status.lines().count() - untracked;
    Some(Worktree {
        uncommitted,
        untracked,
    })
}

/// The changed files, with `before` on each new dated file that sorts before the newest of its
/// folder on the base.
async fn dated(s: &AppState, mut changed: Vec<Changed>) -> Vec<Changed> {
    let added: Vec<String> = changed
        .iter()
        .filter(|f| f.how == How::New)
        .map(|f| f.path.clone())
        .collect();
    for (path, newest) in nit_repo::git::backdated(&s.root, &s.base, &added).await {
        if let Some(f) = changed.iter_mut().find(|f| f.path == path) {
            f.before = Some(newest);
        }
    }
    changed
}

async fn open_for_cli(
    d: &Arc<Daemon>,
    cwd: &Path,
    arg: Option<&str>,
    pr: Option<u64>,
    checkout: Option<&str>,
) -> Value {
    let opened = async {
        let spec = resolve(cwd, arg, pr, checkout, &unsaid).await?;
        let behind = spec.behind.clone();
        Ok::<_, anyhow::Error>((d.open(spec).await?, behind))
    }
    .await;
    let (open, behind) = match opened {
        Ok(opened) => opened,
        Err(e) => return json!({"error": error_json(&e)}),
    };
    let to = review_path(&open.spec.id);
    json!(Opened {
        review: OpenedReview {
            id: open.spec.id.clone(),
            url: format!("{}{to}", address(d.port)),
            link: d.link(&to),
            summary: summary(&open),
        },
        behind,
    })
}

/// How much there is to read in a review just opened, and what to know first. Asked once the
/// browser is on its way: the page needs none of it, and a big diff takes a while to read.
async fn about_for_cli(d: &Arc<Daemon>, id: &str, behind: Option<&str>) -> Value {
    let open = match d.review(id).await {
        Some(Ok(open)) => open,
        Some(Err(e)) => return json!({"error": error_json(&e)}),
        None => return refused("nit has closed this review"),
    };
    let s = &open.state;
    let (files, mut notices) = tokio::join!(s.files(false), notices(s));
    // A checkout nit left behind its pull request is said first: the diff is of older code.
    if let Some(why) = behind {
        let line = format!("{} {why}", term::color::yellow("!"));
        notices.insert(0, (line, Vec::new()));
    }
    // From the file list: the patch isn't written for a count.
    let pieces = files.files();
    json!(About {
        files: s.changed_paths().await.len(),
        add: pieces.iter().map(|p| u64::from(p.add())).sum(),
        del: pieces.iter().map(|p| u64::from(p.del())).sum(),
        notices,
    })
}

/// What won't work, said up front rather than only in the page: `[line, [detail…]]` each. GitHub
/// gets four seconds.
async fn notices(s: &AppState) -> Vec<(String, Vec<String>)> {
    use term::color as c;
    let gh = async {
        let gh = tokio::time::timeout(Duration::from_secs(4), s.github.current(false)).await;
        gh.ok().map(|gh| github_notice(&gh))
    };
    // What Settings → AI runs, asked of the one place that decides it: its words when it can't.
    let ai = async {
        jobs::setup(Some(nit_app::types::JobKind::Ask), Some(&s.repo_scope()))
            .await
            .err()
            .map(|why| (format!("{} AI is off: {why}", c::yellow("!")), Vec::new()))
    };
    let (gh, ai) = tokio::join!(gh, ai);
    gh.map(|g| (g, Vec::new())).into_iter().chain(ai).collect()
}

/// The line about GitHub: the pull request, or why there is none.
fn github_notice(gh: &State) -> String {
    use term::color as c;
    let Unavailable { reason, cause } = match gh {
        State::Ready(ready) => {
            let open = ready.threads.iter().filter(|t| !t.resolved).count();
            let threads = if open == 0 {
                String::new()
            } else {
                c::dim(&format!(
                    " · {open} open {}",
                    if open == 1 { "thread" } else { "threads" }
                ))
            };
            return format!("{} GitHub  PR #{}{threads}", c::green("✓"), ready.pr.number);
        }
        State::Unavailable(why) => why,
    };
    match cause {
        Cause::NoPullRequest => c::dim(&format!(
            "· {reason} Comments stay local until there is one."
        )),
        Cause::SignedOut | Cause::Unanswered | Cause::Other => {
            format!("{} GitHub: {reason}", c::yellow("!"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_without_a_pull_request_keeps_comments_local_rather_than_warning() {
        let no_pr = State::Unavailable(Unavailable {
            reason: "No pull request for feat.".into(),
            cause: Cause::NoPullRequest,
        });
        assert_eq!(
            github_notice(&no_pr),
            "· No pull request for feat. Comments stay local until there is one."
        );
        let signed_out = State::Unavailable(Unavailable {
            reason: "Not signed in to GitHub.".into(),
            cause: Cause::SignedOut,
        });
        assert_eq!(
            github_notice(&signed_out),
            "! GitHub: Not signed in to GitHub."
        );
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=nit", "-c", "user.email=nit@localhost"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// A repository on `feature/example` with `origin/main` and `origin/develop` behind it.
    fn repo_on_a_branch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("worktree");
        std::fs::create_dir(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "base\n").unwrap();
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-qm", "base"]);
        git_in(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(
            &repo,
            &["update-ref", "refs/remotes/origin/develop", "HEAD"],
        );
        git_in(&repo, &["checkout", "-qb", "feature/example"]);
        std::fs::write(repo.join("a.txt"), "feature\n").unwrap();
        git_in(&repo, &["commit", "-qam", "feature"]);
        (dir, repo)
    }

    #[tokio::test]
    async fn a_folder_review_uses_the_base_and_branch_it_was_given() {
        let (_dir, repo) = repo_on_a_branch();
        let spec = folder_spec(&repo, Some("origin/develop"), Some("feature/example"))
            .await
            .unwrap();
        assert_eq!(spec.base, "origin/develop");
        assert_eq!(
            std::fs::canonicalize(&spec.root).unwrap(),
            std::fs::canonicalize(&repo).unwrap()
        );
        assert_eq!((spec.pr, spec.title), (None, None));
        // Without a base, the folder's default base is used.
        let default = folder_spec(&repo, None, Some("feature/example"))
            .await
            .unwrap();
        assert_eq!(default.base, "main");
    }

    #[tokio::test]
    async fn a_folder_on_another_branch_is_refused_without_switching() {
        let (_dir, repo) = repo_on_a_branch();
        let err = folder_spec(&repo, Some("origin/develop"), Some("main"))
            .await
            .unwrap_err();
        let e = NitError::of(&err);
        assert_eq!(e.title, "This folder is on another branch");
        let detail = e.detail.unwrap();
        assert!(detail.contains("feature/example"), "{detail}");
        assert!(detail.contains("main"), "{detail}");
        assert_eq!(
            nit_repo::git::current_branch(&repo).await,
            "feature/example"
        );
        // A subfolder resolves to the same repository and branch.
        let sub = repo.join("src");
        std::fs::create_dir(&sub).unwrap();
        let err = folder_spec(&sub, None, Some("main")).await.unwrap_err();
        assert_eq!(NitError::of(&err).title, "This folder is on another branch");
        assert_eq!(
            nit_repo::git::current_branch(&repo).await,
            "feature/example"
        );
    }

    #[test]
    fn base_and_branch_need_a_folder_target() {
        let e = NitError::of(&not_a_folder("main", true, false));
        assert_eq!(
            e.title,
            "base applies to a folder target, not a branch or pull request"
        );
        let e = NitError::of(&not_a_folder("open", false, true));
        assert_eq!(
            e.title,
            "branch applies to a folder target, not the review open in a page"
        );
        let e = NitError::of(&not_a_folder("2223", true, true));
        assert_eq!(
            e.title,
            "base and branch apply to a folder target, not a branch or pull request"
        );
    }
}
