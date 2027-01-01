//! The Launchpad at `/`: the reviews that are open or remembered, and opening one from the page.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::operations::{self, Operations};
use super::spec::{resolve, resolve_alone, specs, Spec};
use super::{folder, spec_or_404, Daemon, Open};
use crate::server::{self, fail, ok, ApiResult};
use crate::this_nit::VERSION;
use nit_app::error::NitError;
use nit_app::progress::{unsaid, Say};
use nit_app::sync::lock;
use nit_app::term;
use nit_app::types::{JobKind, RunState};
use nit_code::rating::Rating;
use nit_repo::github::read::WaitingPullRequest;
use nit_repo::{checkout, git, github};

pub(super) async fn launchpad_page(State(d): State<Arc<Daemon>>) -> Response {
    server::index(&d.settings).into_response()
}

pub(super) async fn panel_page(State(d): State<Arc<Daemon>>) -> Response {
    server::panel(&d.settings).into_response()
}

/// The reviews nit remembers, newest first: where each is, how many comments wait to be posted,
/// and the AI work running in it now.
pub(super) async fn launchpad(State(d): State<Arc<Daemon>>) -> Json<Launchpad> {
    let unposted = d.settings.unposted().unwrap_or_default();
    let viewed = d.settings.viewed_by_review().unwrap_or_default();
    let open: HashMap<String, Open> = lock(&d.reviews).clone();
    let reviews = specs()
        .into_iter()
        .map(|spec| {
            let running = open.get(&spec.id).and_then(|o| {
                let job = o.state.agent.job().filter(|j| j.state == RunState::Running);
                let run = o
                    .state
                    .agent
                    .state()
                    .filter(|r| r.state == RunState::Running);
                match (job, run) {
                    (Some(job), _) => Some(Running::from(job.kind)),
                    (None, Some(_)) => Some(Running::Apply),
                    _ => None,
                }
            });
            let (branch, base) = spec.shown();
            let marks = viewed.get(&spec.key).map_or(&[][..], Vec::as_slice);
            RecentReview {
                web: web_of(&spec),
                folder: folder(&spec.clone),
                root: term::tilde(&spec.root),
                clone: (!spec.clone.starts_with(nit_repo::copies::dir()))
                    .then(|| term::tilde(&spec.clone)),
                branch,
                base,
                reopen: spec.reopens_in().map(|p| p.display().to_string()),
                drafts: unposted.get(&spec.key).copied().unwrap_or(0),
                open: open.contains_key(&spec.id),
                running,
                archived: spec.archived_at.is_some(),
                rating: server::kept_rating(&d.settings, &spec.key),
                progress: server::kept_shape(&d.settings, &spec.key).map(|s| s.progress(marks)),
                opened_at: spec.opened_at,
                pr: spec.pr,
                title: spec.title,
                repo: spec.repo,
                id: spec.id,
            }
        })
        .collect();
    Json(Launchpad {
        reviews,
        version: VERSION.to_owned(),
    })
}

/// `/api/launchpad`: the reviews nit remembers, and this nit's version.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Launchpad {
    reviews: Vec<RecentReview>,
    version: String,
}

/// A review nit remembers, as the Launchpad lists it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct RecentReview {
    id: String,
    repo: Option<String>,
    /// The repository's page on its host, when nit knows where it is.
    web: Option<String>,
    folder: String,
    root: String,
    /// Your own clone of the repository; none when nit made the copy it reviews.
    clone: Option<String>,
    branch: String,
    base: String,
    title: Option<String>,
    pr: Option<u64>,
    /// The clone to check its pull request out in again, when the folder it was in is gone.
    reopen: Option<String>,
    drafts: usize,
    open: bool,
    running: Option<Running>,
    opened_at: i64,
    /// Off the list until it opens again, or is brought back.
    archived: bool,
    /// How much its change asked of a reviewer when nit last read it.
    rating: Option<Rating>,
    /// How far you have read it. None until it loads once.
    progress: Option<server::Progress>,
}

/// The AI work running in a review now: a co-review, a question, a reading guide, learning from
/// it, or applying comments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "RunningWork"))]
pub(crate) enum Running {
    Review,
    Ask,
    Guide,
    Learn,
    Apply,
}

impl From<JobKind> for Running {
    fn from(kind: JobKind) -> Self {
        match kind {
            JobKind::Review => Self::Review,
            JobKind::Ask => Self::Ask,
            JobKind::Guide => Self::Guide,
            JobKind::Learn => Self::Learn,
        }
    }
}

/// Reads a review's change again without opening it, so its row says what its folder has now.
/// `read` is false when the folder is gone or on another branch: the row is as it was.
pub(super) async fn read_review(
    State(d): State<Arc<Daemon>>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult {
    let read = d
        .read_again(spec_or_404(&id)?)
        .await
        .map_err(|e| fail(410, super::cannot_open(&e)))?;
    ok(json!({ "read": read }))
}

/// The files of a review's change, for the Launchpad to draw it before it is opened.
pub(super) async fn review_map(
    State(d): State<Arc<Daemon>>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult {
    let spec = spec_or_404(&id)?;
    let viewed = d.settings.viewed_by_review().unwrap_or_default();
    let marks = viewed.get(&spec.key).map_or(&[][..], Vec::as_slice);
    ok(server::kept_shape(&d.settings, &spec.key).map(|s| s.map(marks)))
}

/// Pull requests that ask for your review (`pullRequests`) and those you reviewed that changed
/// since (`changed`), on each forge of the repositories nit knows. Each says which clone it can be
/// opened in (`clone`), and the review already open for it (`review`). A forge you aren't signed in
/// to is in `signedOut`; one that didn't answer is in `failed`, with why, and its pull requests
/// are the ones it last gave.
pub(super) async fn waiting(
    State(d): State<Arc<Daemon>>,
    Query(fresh): Query<crate::server::Fresh>,
) -> Json<Waiting> {
    // Asked by hand: GitHub is asked now, however new the kept answer is.
    Json(find_waiting(&d, fresh.asked()).await)
}

/// `/api/launchpad/waiting`: the pull requests that wait for you, as the Launchpad lists them.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Waiting {
    pub(crate) pull_requests: Vec<WaitingPullRequest>,
    /// Those you reviewed that changed since.
    changed: Vec<WaitingPullRequest>,
    hosts: Vec<String>,
    /// The hosts you aren't signed in to.
    signed_out: Vec<String>,
    /// The hosts that couldn't be asked: their pull requests are the ones last heard of.
    failed: Vec<Unanswered>,
}

/// A host that couldn't be asked, and why, in its words.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Unanswered {
    host: String,
    why: String,
}

/// How long an answer from GitHub stands for every page and the background look: its search is
/// slow and limited to thirty a minute. Half the minute they each ask at, so none of them is
/// handed an answer from before its last ask.
const WAITING_KEPT: Duration = Duration::from_secs(30);

/// The pull requests that wait for you, as the Launchpad lists them.
async fn find_waiting(d: &Daemon, fresh: bool) -> Waiting {
    let mut cache = d.waiting.lock().await;
    if let Some((at, found)) = cache.as_ref().filter(|_| !fresh) {
        if at.elapsed() < WAITING_KEPT {
            return found.clone();
        }
    }
    let last = cache.as_ref().map_or_default(|(_, found)| found.clone());
    let specs = specs();
    let mut hosts: Vec<String> = specs.iter().filter_map(|s| s.host.clone()).collect();
    hosts.sort();
    hosts.dedup();
    let mut found = Waiting::default();
    for host in &hosts {
        let (requested, reviewed) = match github::read::for_you(host).await {
            Ok(Some(you)) => (you.requested, you.changed),
            Ok(None) => {
                found.signed_out.push(host.clone());
                continue;
            }
            Err(why) => {
                found.failed.push(Unanswered {
                    host: host.clone(),
                    why,
                });
                (
                    of_host(&last.pull_requests, host),
                    of_host(&last.changed, host),
                )
            }
        };
        // One you reviewed and are asked to review again is a request: said once, there.
        let asked: Vec<String> = requested.iter().map(|pr| pr.url.clone()).collect();
        let place = |pr| placed(pr, host, &specs);
        found.pull_requests.extend(requested.into_iter().map(place));
        found.changed.extend(
            reviewed
                .into_iter()
                .filter(|pr| !asked.contains(&pr.url))
                .map(place),
        );
    }
    found.hosts = hosts;
    *cache = Some((Instant::now(), found.clone()));
    found
}

/// The pull requests in `list` that are on `host`.
fn of_host(list: &[WaitingPullRequest], host: &str) -> Vec<WaitingPullRequest> {
    let start = format!("https://{host}/");
    list.iter()
        .filter(|pr| pr.url.starts_with(&start))
        .cloned()
        .collect()
}

/// A pull request on `host` with the clone it can be opened in (`clone`) and the review already
/// open for it (`review`), from the reviews nit remembers. A folder deleted since is neither: the
/// pull request is checked out again instead.
fn placed(mut pr: WaitingPullRequest, host: &str, specs: &[Spec]) -> WaitingPullRequest {
    let known = |s: &&Spec| reviews(s, host, &pr.repo);
    let clone = specs
        .iter()
        .find(|s| known(s) && s.clone.is_dir())
        .map(|s| s.clone.display().to_string());
    let review = specs
        .iter()
        .filter(known)
        .filter(|s| s.pr == Some(pr.number) && s.title.is_some() && s.root.is_dir())
        // The one against its own base, before one compared with another.
        .min_by_key(|s| s.pr_base.is_some())
        .map(|s| s.id.clone());
    pr.clone = clone;
    pr.web = page(host, &pr.repo);
    pr.review = review;
    pr
}

/// How often nit looks for new review requests in the background, to notify you of them. A
/// request is news the minute it is made: one search a minute is well inside GitHub's limit.
const LOOK_FOR_REQUESTS: Duration = Duration::from_mins(1);

/// Looks for pull requests that ask for your review every minute while the server runs, and
/// notifies you of each new one. The first look says what came while nit wasn't running as one.
pub(super) async fn notify_review_requests(d: Arc<Daemon>) {
    let mut after_start = true;
    let mut stopping = d.stopping.subscribe();
    let mut tick = tokio::time::interval(LOOK_FOR_REQUESTS);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = stopping.wait_for(|stop| *stop) => return,
        }
        let settings = nit_app::conf::file::ConfigFile::shared()
            .get()
            .config
            .notifications
            .clone();
        if !crate::notes::allowed(&settings, crate::notes::Kind::ReviewRequest) {
            continue;
        }
        let found = find_waiting(&d, false).await;
        let prs = &found.pull_requests;
        for (note, keys) in crate::notes::waiting_notes(prs, |k| d.notifier.said(k), after_start) {
            if d.notify(&note) {
                d.notifier.mark_said(&keys);
            }
        }
        after_start = false;
    }
}

#[derive(Deserialize)]
pub(super) struct ArchiveBody {
    archived: bool,
}

/// Archives a review, or brings it back: its drafts and viewed marks stay, and opening it again
/// brings it back too.
pub(super) async fn archive_review(
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ArchiveBody>,
) -> ApiResult {
    if !super::spec::archive(&id, body.archived) {
        return Err(super::no_such_review());
    }
    ok(json!({"ok": true}))
}

#[derive(Deserialize)]
pub(super) struct OpenBody {
    clone: PathBuf,
    target: Option<String>,
}

/// The page of the repository `spec` reviews, on the host its remote is on.
fn web_of(spec: &Spec) -> Option<String> {
    page(spec.host.as_deref()?, spec.repo.as_deref()?)
}

/// The page of `repo` (`owner/name`) on `host`.
fn page(host: &str, repo: &str) -> Option<String> {
    let (owner, name) = repo.split_once('/')?;
    let remote = git::Remote {
        host: host.into(),
        owner: owner.into(),
        name: name.into(),
    };
    Some(remote.web())
}

/// Whether `spec` is a review of `repo` (`acme/shop`) on `host`.
pub(super) fn reviews(spec: &Spec, host: &str, repo: &str) -> bool {
    spec.host.as_deref() == Some(host)
        && spec
            .repo
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case(repo))
}

/// `POST /api/v1/opens`: opens a review from the Launchpad, in a clone nit has reviewed before,
/// as an `open-review` operation: its steps and the review's id are told as it goes.
pub(super) async fn open_here(
    State(d): State<Arc<Daemon>>,
    Json(body): Json<OpenBody>,
) -> ApiResult {
    if !specs().iter().any(|s| s.clone == body.clone) {
        return Err(fail(400, "nit hasn't reviewed in that folder"));
    }
    let daemon = Arc::clone(&d);
    let op = Operations::start(&d, "open-review", move |say| async move {
        opened(daemon, body.clone, body.target, &*say)
            .await
            .map_err(|e| fail(400, NitError::of(&e).one_line()))
    });
    Ok(operations::accepted(&op))
}

/// Fetches a pull request whose row is on show, so opening it has only to check it out. The page
/// asks and goes on: there is nothing to tell it.
pub(super) async fn open_ahead(Json(body): Json<OpenBody>) -> Response {
    let number = body.target.as_deref().and_then(|t| t.parse().ok());
    if let Some(number) = number.filter(|_| specs().iter().any(|s| s.clone == body.clone)) {
        tokio::spawn(async move { checkout::fetch_ahead(&body.clone, number).await });
    }
    Json(json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
pub(super) struct OtherBody {
    target: String,
}

/// Opens another review in the clone of the review a page is on: a branch on its own, a commit on
/// its own, or a pull request. A review with nothing in it offers these.
pub(super) async fn open_other(
    State(d): State<Arc<Daemon>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<OtherBody>,
) -> ApiResult {
    let open = d.review_or(&id).await?;
    let target = body.target.trim();
    if target.is_empty() {
        return Err(fail(400, "Name a branch, a commit or a pull request."));
    }
    let target = Some(target.to_owned());
    let id = opened(d, open.spec.clone, target, &unsaid)
        .await
        .map_err(|e| fail(400, NitError::of(&e).one_line()))?;
    ok(id)
}

/// What a review can be compared with: what it is now (`base`), its pull request's own base, the
/// origin's default branch, what this folder was compared with before, and the branches.
pub(super) async fn bases(State(d): State<Arc<Daemon>>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let open = d.review_or(&id).await?;
    let root = &open.spec.root;
    let (default, branches) = tokio::join!(git::resolve_base(root, None), git::branches(root));
    let mut used: Vec<String> = Vec::new();
    for spec in specs().into_iter().filter(|s| s.root == *root) {
        if !used.contains(&spec.base) {
            used.push(spec.base);
        }
    }
    ok(Bases {
        base: open.spec.base.clone(),
        pull_request: open.spec.own_base().map(str::to_owned),
        default: default.ok(),
        used,
        branches,
    })
}

/// What a review can be compared with (`/api/bases`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bases {
    base: String,
    /// Its own base, for a pull request opened by number.
    pull_request: Option<String>,
    default: Option<String>,
    /// What this folder was compared with before, the latest first.
    used: Vec<String>,
    /// Its branches and its remotes', the latest first, each with its last commit.
    branches: Vec<git::Branch>,
}

#[derive(Deserialize)]
pub(super) struct BaseBody {
    base: String,
}

/// Opens the review of the same folder compared with another base: a branch or a commit.
pub(super) async fn change_base(
    State(d): State<Arc<Daemon>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<BaseBody>,
) -> ApiResult {
    let open = d.review_or(&id).await?;
    let named = body.base.trim();
    if named.is_empty() {
        return Err(fail(400, "Name a branch or a commit."));
    }
    let opened = async {
        let base = git::resolve_base(&open.spec.root, Some(named)).await?;
        d.open(open.spec.against(base)).await
    }
    .await
    .map_err(|e| fail(400, NitError::of(&e).one_line()))?;
    ok(json!({"id": opened.spec.id}))
}

/// The review of `target` in `clone`, opened: `{ id }`, each step told to `say` on the way.
async fn opened(
    d: Arc<Daemon>,
    clone: PathBuf,
    target: Option<String>,
    say: &Say,
) -> anyhow::Result<Value> {
    let spec = match target.as_deref() {
        Some(target) => resolve_alone(&clone, target, say).await?,
        None => resolve(&clone, None, None, None, say).await?,
    };
    Ok(json!({"id": d.open(spec).await?.spec.id}))
}

/// The page's refresh after the code changed underneath it: a pull request's worktree is brought
/// up to its head first, then the review opens again, with its HEAD and merge base read afresh.
/// Its pages reconnect on their own; drafts and viewed marks are in the store and stay.
pub(super) async fn refresh_review(
    State(d): State<Arc<Daemon>>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult {
    let open = d.review_or(&id).await?;
    // A refresh opens the review anew and lets this one go. A pass or job still running in
    // it would go on unseen, and a second could start beside it in the same checkout.
    let busy = || {
        Err(fail(
            409,
            "AI is still working on this review. Refresh once it has finished, or stop it first.",
        ))
    };
    if open.state.agent.busy() {
        return busy();
    }
    // Why the checkout is still behind its pull request, when nit left it there.
    let mut behind = None;
    if let (Some(_), Some(number)) = (&open.spec.title, open.spec.pr) {
        let pr = checkout::PrRef {
            owner: None,
            name: None,
            number,
        };
        match checkout::checkout_pr(&open.spec.clone, &pr, None, &unsaid).await {
            Ok(opened) => behind = opened.behind,
            Err(e) => {
                term::error(&e);
                return Err(fail(
                    502,
                    format!("Couldn't update the pull request's checkout: {e}"),
                ));
            }
        }
    }
    // One may have started while the checkout was brought up to date.
    if open.state.agent.busy() {
        return busy();
    }
    lock(&d.reviews).remove(&id);
    let _ = open.state.stopping.send(true);
    drop(open);
    d.review_or(&id).await?;
    ok(json!({"ok": true, "behind": behind}))
}

#[cfg(test)]
mod bases_tests {
    /// The bases a review can be against: the pull request's in camelCase, null when none.
    #[test]
    fn bases_name_the_pull_requests_base_in_camel_case() {
        let bases = super::Bases {
            base: "main".into(),
            pull_request: None,
            default: Some("main".into()),
            used: vec!["develop".into()],
            branches: Vec::new(),
        };
        assert_eq!(
            serde_json::json!(bases),
            serde_json::json!({"base": "main", "pullRequest": null, "default": "main", "used": ["develop"], "branches": []})
        );
    }
}

#[cfg(test)]
mod answer_tests {
    use super::*;

    /// A review's row, as the Launchpad reads it.
    #[test]
    fn a_recent_review_is_its_row_in_camel_case() {
        let row = RecentReview {
            id: "r1".into(),
            repo: Some("acme/shop".into()),
            web: Some("https://github.com/acme/shop".into()),
            folder: "shop".into(),
            root: "~/shop".into(),
            clone: Some("~/shop".into()),
            branch: "fix/cart".into(),
            base: "main".into(),
            title: None,
            pr: Some(7),
            reopen: None,
            drafts: 2,
            open: true,
            running: Some(Running::from(JobKind::Guide)),
            opened_at: 5,
            archived: false,
            rating: None,
            progress: None,
        };
        assert_eq!(
            json!(Launchpad {
                reviews: vec![row],
                version: "1.0.0".into()
            }),
            json!({"reviews": [{
                "id": "r1", "repo": "acme/shop", "web": "https://github.com/acme/shop", "folder": "shop", "root": "~/shop",
                "clone": "~/shop", "branch": "fix/cart", "base": "main", "title": null, "pr": 7, "reopen": null,
                "drafts": 2, "open": true, "running": "guide", "openedAt": 5, "archived": false,
                "rating": null, "progress": null,
            }], "version": "1.0.0"})
        );
        assert_eq!(json!(Running::Apply), json!("apply"));
    }

    /// A review links to its repository's page only when nit knows both the host and the name.
    #[test]
    fn a_review_links_its_repository_page_on_its_own_host() {
        let mut spec = Spec::of("/r".into(), "/r".into(), "main".into());
        assert_eq!(web_of(&spec), None);
        spec.repo = Some("acme/shop".into());
        assert_eq!(web_of(&spec), None);
        spec.host = Some("git.acme.dev".into());
        assert_eq!(
            web_of(&spec).as_deref(),
            Some("https://git.acme.dev/acme/shop")
        );
    }

    /// The pull requests that wait, with the hosts that couldn't be asked.
    #[test]
    fn waiting_says_the_hosts_signed_out_and_those_that_failed() {
        let waiting = Waiting {
            hosts: vec!["github.com".into(), "ghe.acme.com".into()],
            signed_out: vec!["ghe.acme.com".into()],
            failed: vec![Unanswered {
                host: "github.com".into(),
                why: "API rate limit exceeded".into(),
            }],
            ..Waiting::default()
        };
        assert_eq!(
            json!(waiting),
            json!({
                "pullRequests": [], "changed": [], "hosts": ["github.com", "ghe.acme.com"],
                "signedOut": ["ghe.acme.com"],
                "failed": [{"host": "github.com", "why": "API rate limit exceeded"}],
            })
        );
    }

    #[test]
    fn a_hosts_pull_requests_are_those_at_its_address() {
        let pr = |url: &str| WaitingPullRequest {
            repo: "acme/shop".into(),
            number: 1,
            title: String::new(),
            url: url.into(),
            author: String::new(),
            updated_at: String::new(),
            draft: false,
            body: None,
            your_review: None,
            clone: None,
            web: None,
            review: None,
        };
        let list = [
            pr("https://github.com/acme/shop/pull/1"),
            pr("https://github.com.evil/acme/shop/pull/1"),
        ];
        assert_eq!(of_host(&list, "github.com"), [list[0].clone()]);
    }
}
