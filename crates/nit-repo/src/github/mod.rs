//! GitHub, over its GraphQL and REST APIs. Everything is lazy and cached so the page never waits on the
//! network: the pull request and its threads load in the background.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::fetch::Origin;
use crate::git::{self, Host, Remote};

pub mod alerts;
pub mod api;
#[cfg(test)]
mod page;
pub mod post;
pub mod read;
pub mod types;

use api::{token, Api, ApiError, NOT_SIGNED_IN, SIGN_INS};
use nit_app::types::Draft;
use post::{comment_of, fetch_marks, placed_here, send, send_marks, Marks, MarksError};
use read::{
    fetch_details, fetch_threads, find_pr, pull_request, vars, Annotation, MyReview, Person,
    RESOLVE, UNRESOLVE,
};
use types::{Check, Posted, PullRequest, Review, ReviewEvent, Thread};

/// A review's connection: signed in, with its pull request found.
struct Ctx {
    api: Api,
    repo: Remote,
    /// Where the pull request's commits are fetched from, with the same sign-in.
    origin: Origin,
    viewer: String,
    /// The pull request's node id, for mutations.
    id: String,
    pr: PullRequest,
}

impl Ctx {
    fn vars(&self) -> Value {
        vars(&self.repo.owner, &self.repo.name, self.pr.number)
    }
}

/// Why GitHub's API can't be asked about a repository.
enum NoApi {
    NoOrigin,
    /// The origin is on `host`, which runs something other than GitHub.
    Elsewhere {
        runs: Host,
        host: String,
    },
    SignedOut,
}

const NO_ORIGIN: &str = "This repo has no origin remote on GitHub.";

/// The repository's origin, and GitHub's API signed in to read it.
async fn api_for(root: &Path) -> Result<(Remote, Api), NoApi> {
    let repo = git::origin(root).await.ok_or(NoApi::NoOrigin)?;
    let runs = Host::of(&repo.host);
    if runs != Host::GitHub {
        let host = repo.host;
        return Err(NoApi::Elsewhere { runs, host });
    }
    let token = token(&repo.host).await.ok_or(NoApi::SignedOut)?;
    let api = Api::new(&repo.host, &token);
    Ok((repo, api))
}

/// Why the pull request's page on its host isn't read, for the page and the terminal: what the
/// review does all the same, and what a sign-in adds where nit has one to offer.
fn without_api(why: NoApi) -> NoConnection {
    const WORKS: &str =
        "The diff, your notes, a pull request opened by number and its new commits work by git alone";
    const ADDS: &str = "title, description, comments, checks and posting a review";
    match why {
        NoApi::NoOrigin => NoConnection::Other(NO_ORIGIN.into()),
        NoApi::SignedOut => NoConnection::SignedOut(format!(
            "{NOT_SIGNED_IN} {WORKS}. Signing in (`gh auth login`, or a token in Settings → GitHub) adds the pull request's {ADDS}."
        )),
        NoApi::Elsewhere { runs, host } => NoConnection::Other(format!(
            "{host} is {}, and nit reads a pull request's {ADDS} from GitHub only. {WORKS}.",
            runs.name()
        )),
    }
}

/// What nit knows of the pull request, as the page reads it (`GitHubState`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "GitHubState"))]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum State {
    Ready(Box<Ready>),
    Unavailable(#[cfg_attr(test, ts(as = "UnavailableJson"))] Unavailable),
}

/// Why there is no pull request to show, in words and as a [`Cause`].
#[derive(Debug, Clone, Serialize)]
#[serde(into = "UnavailableJson")]
pub struct Unavailable {
    pub reason: String,
    pub cause: Cause,
}

/// Why there is no pull request to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// No sign-in was found: the one cause a sign-in puts right.
    SignedOut,
    /// The branch has no pull request yet.
    NoPullRequest,
    /// GitHub was asked and gave no answer nit could use, so whether the branch has a pull
    /// request isn't known.
    Unanswered,
    /// No remote, or a host nit doesn't read.
    Other,
}

/// Why there is no pull request to show, as the page reads it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "GitHubUnavailable"))]
#[serde(rename_all = "camelCase")]
struct UnavailableJson {
    reason: String,
    /// The page offers a sign-in only then: not for a host nit doesn't read, a pull request
    /// that isn't there, or GitHub not answering.
    signed_out: bool,
    /// Whether the branch has a pull request isn't known.
    unanswered: bool,
}

impl From<Unavailable> for UnavailableJson {
    fn from(u: Unavailable) -> Self {
        Self {
            signed_out: u.cause == Cause::SignedOut,
            unanswered: u.cause == Cause::Unanswered,
            reason: u.reason,
        }
    }
}

impl State {
    /// The state once connected, when it is.
    #[must_use]
    pub fn ready(&self) -> Option<&Ready> {
        match self {
            Self::Ready(ready) => Some(ready),
            Self::Unavailable(_) => None,
        }
    }

    fn unavailable(why: &NoConnection) -> Self {
        Self::Unavailable(Unavailable {
            reason: why.to_string(),
            cause: match why {
                NoConnection::SignedOut(_) => Cause::SignedOut,
                NoConnection::NoPullRequest(_) => Cause::NoPullRequest,
                NoConnection::Other(_) => Cause::Other,
            },
        })
    }

    fn unanswered(error: &ApiError) -> Self {
        Self::Unavailable(Unavailable {
            reason: error.to_string(),
            cause: Cause::Unanswered,
        })
    }
}

/// The state once connected: the pull request, its threads and checks, and the local checkout.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    pub pr: PrState,
    pub viewer: String,
    pub threads: Vec<Thread>,
    pub body: String,
    pub author: Option<Person>,
    pub draft: bool,
    /// Milliseconds since 1970.
    pub opened_at: Option<i64>,
    pub checks: Vec<Check>,
    pub annotations: Vec<Annotation>,
    /// What reviews say so far, where the branch's rules ask for them; none where they don't.
    #[cfg_attr(
        test,
        ts(type = "\"APPROVED\" | \"CHANGES_REQUESTED\" | \"REVIEW_REQUIRED\" | null")
    )]
    pub decision: Option<String>,
    pub my_review: Option<MyReview>,
    pub local: Local,
}

/// The pull request, as the state has it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "PullRequest"))]
#[serde(rename_all = "camelCase")]
pub struct PrState {
    /// Its node id, for mutations.
    pub id: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub head_sha: String,
    /// `origin/<base>`, where its own diff starts.
    pub base: Option<String>,
    /// Where its own diff starts in this checkout; none when its base was never fetched.
    pub merge_base: Option<String>,
}

/// The checkout the review is in.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Local {
    pub head_sha: String,
    pub dirty: bool,
}

/// The state once connected, read from GitHub and the checkout.
async fn ready_state(c: &Ctx, root: &Path) -> Result<Ready, ApiError> {
    let (owner, name, number) = (&c.repo.owner, &c.repo.name, c.pr.number);
    let (threads, details, head_sha, status) = tokio::join!(
        fetch_threads(&c.api, owner, name, number),
        fetch_details(&c.api, owner, name, number, &c.viewer),
        git::head(root),
        git::out(root, ["status", "--porcelain"]),
    );
    let (threads, d) = (threads?, details?);
    // What a review compared with something else places the conversation's removed lines by.
    let base = d.base.map(|name| format!("origin/{name}"));
    let merge_base = match &base {
        Some(base) => git::merge_base(root, base).await,
        None => None,
    };
    Ok(Ready {
        pr: PrState {
            id: c.id.clone(),
            number,
            title: d.title,
            url: c.pr.url.clone(),
            state: d.state,
            head_sha: d.head_sha,
            base,
            merge_base,
        },
        viewer: c.viewer.clone(),
        threads,
        body: d.body,
        author: d.author,
        draft: d.draft,
        opened_at: d.opened_at,
        checks: d.checks,
        annotations: d.annotations,
        decision: d.decision,
        my_review: d.my_review,
        local: Local {
            head_sha,
            dirty: !status.is_empty(),
        },
    })
}

/// Why there is no connection to GitHub: for a review, to its pull request.
#[derive(Debug, Clone, thiserror::Error)]
pub enum NoConnection {
    /// No sign-in was found: the one reason a sign-in puts right.
    #[error("{0}")]
    SignedOut(String),
    /// The branch, which has no pull request.
    #[error("No pull request for {0}.")]
    NoPullRequest(String),
    /// No remote, or a host nit doesn't read.
    #[error("{0}")]
    Other(String),
}

/// How far a sign-in got: a connection, or the reason there is none.
type Connection = Result<Arc<Ctx>, NoConnection>;

/// How long a reason or a state stands before nit looks again: "not signed in" and "no pull
/// request" are true only until you sign in or open one.
const STANDS_FOR: Duration = Duration::from_secs(30);

/// What was made in an epoch, when, and for which branch.
struct Kept<T> {
    epoch: u64,
    at: Instant,
    branch: String,
    value: T,
}

impl<T> Kept<T> {
    fn new(epoch: u64, branch: String, value: T) -> Self {
        Self {
            epoch,
            at: Instant::now(),
            branch,
            value,
        }
    }

    /// Made in this epoch, for the branch the worktree is on: another branch has its own pull
    /// request.
    fn is_current(&self, epoch: u64, branch: &str) -> bool {
        self.epoch == epoch && self.branch == branch
    }

    /// Made less than [`STANDS_FOR`] ago.
    fn is_fresh(&self) -> bool {
        self.at.elapsed() < STANDS_FOR
    }
}

/// The connection kept, when it still stands. An open pull request's stands until
/// `reconnect`. A reason stands for [`STANDS_FOR`], and not at all when the state is asked for
/// afresh; so does a merged or closed pull request, since the branch can open another.
fn standing(
    kept: Option<&Kept<Connection>>,
    epoch: u64,
    branch: &str,
    afresh: bool,
) -> Option<Connection> {
    let kept = kept.filter(|k| k.is_current(epoch, branch))?;
    let stands = match &kept.value {
        Ok(c) if c.pr.state == "OPEN" => true,
        _ => !afresh && kept.is_fresh(),
    };
    stands.then(|| kept.value.clone())
}

struct Inner {
    root: PathBuf,
    branch: String,
    forced_pr: Option<u64>,
    /// Bumped by `reconnect`: a connection or state from before it is stale. So is one from before
    /// a token was saved (`SIGN_INS`).
    epoch: AtomicU64,
    ctx: Mutex<Option<Kept<Connection>>>,
    state: Mutex<Option<Kept<Arc<State>>>>,
}

/// GitHub for one review. Cheap to clone: clones share the connection and the cache.
#[derive(Clone)]
pub struct GitHub(Arc<Inner>);

impl GitHub {
    #[must_use]
    pub fn new(root: &Path, branch: &str, forced_pr: Option<u64>) -> Self {
        Self(Arc::new(Inner {
            root: root.to_owned(),
            branch: branch.to_owned(),
            forced_pr,
            epoch: AtomicU64::new(0),
            ctx: Mutex::new(None),
            state: Mutex::new(None),
        }))
    }

    /// The pull request the review was opened for by number, when it was.
    #[must_use]
    pub fn forced_pr(&self) -> Option<u64> {
        self.0.forced_pr
    }

    /// The branch the review's folder is on now; the one it opened on when git can't say.
    async fn branch(&self) -> String {
        let now = git::current_branch(&self.0.root).await;
        if now.is_empty() || now == "HEAD" {
            self.0.branch.clone()
        } else {
            now
        }
    }

    async fn open(&self, branch: &str) -> Result<Result<Ctx, NoConnection>, ApiError> {
        let (repo, api) = match api_for(&self.0.root).await {
            Ok(found) => found,
            Err(why) => return Ok(Err(without_api(why))),
        };
        let at = git::head(&self.0.root).await;
        let forced = self.0.forced_pr;
        let Some(number) = find_pr(&api, &repo.owner, &repo.name, branch, &at, forced).await?
        else {
            return Ok(Err(NoConnection::NoPullRequest(branch.to_owned())));
        };
        let (viewer, id, pr) = pull_request(&api, &repo.owner, &repo.name, number).await?;
        Ok(Ok(Ctx {
            origin: api.origin(&repo),
            api,
            repo,
            viewer,
            id,
            pr,
        }))
    }

    /// Callers at the same time share one sign-in, as they shared one promise in the Bun server.
    async fn connect(&self) -> Connection {
        // A failed sign-in or network error is tried again next time.
        self.look(false)
            .await
            .unwrap_or_else(|e| Err(NoConnection::Other(e.to_string())))
    }

    /// The connection, or why there is none; an error is GitHub not answering, which is neither.
    /// `afresh` looks again where the last look found no sign-in or pull request.
    async fn look(&self, afresh: bool) -> Result<Connection, ApiError> {
        let mut slot = self.0.ctx.lock().await;
        let epoch = self.epoch();
        let branch = self.branch().await;
        if let Some(kept) = standing(slot.as_ref(), epoch, &branch, afresh) {
            return Ok(kept);
        }
        let c = self.open(&branch).await?.map(Arc::new);
        *slot = Some(Kept::new(epoch, branch, c.clone()));
        Ok(c)
    }

    /// The state, kept for [`STANDS_FOR`], with its threads at their lines in the checkout as it
    /// is now. `fresh` asks again.
    pub async fn current(&self, fresh: bool) -> Arc<State> {
        let mut kept = self.0.state.lock().await;
        let epoch = self.epoch();
        let branch = self.branch().await;
        if let Some(k) = kept.as_ref() {
            if !fresh && k.is_current(epoch, &branch) && k.is_fresh() {
                let state = Arc::clone(&k.value);
                drop(kept);
                return self.placed(state).await;
            }
        }
        let state = Arc::new(match self.look(fresh).await {
            Err(e) => State::unanswered(&e),
            Ok(Err(why)) => State::unavailable(&why),
            Ok(Ok(c)) => ready_state(&c, &self.0.root)
                .await
                .map_or_else(|e| State::unanswered(&e), |r| State::Ready(Box::new(r))),
        });
        *kept = Some(Kept::new(epoch, branch, Arc::clone(&state)));
        drop(kept);
        self.placed(state).await
    }

    /// `state` with its threads at their lines in the checkout as it is now: kept for a while,
    /// GitHub's answer outlives edits made here since.
    async fn placed(&self, state: Arc<State>) -> Arc<State> {
        let State::Ready(ready) = &*state else {
            return state;
        };
        let mut ready = ready.clone();
        let threads = std::mem::take(&mut ready.threads);
        let (number, head) = (ready.pr.number, &ready.pr.head_sha);
        let origin = self.kept_origin().await;
        ready.threads = placed_here(&self.0.root, &origin, number, head, threads).await;
        Arc::new(State::Ready(ready))
    }

    /// Where the kept connection fetches from, without connecting again; the origin as git
    /// reaches it when there is none.
    async fn kept_origin(&self) -> Origin {
        let kept = self.0.ctx.lock().await;
        kept.as_ref()
            .and_then(|k| k.value.as_ref().ok())
            .map_or_else(Origin::default, |c| c.origin.clone())
    }

    /// Signs in, finds the PR and loads its threads while the page loads.
    pub fn warm(&self) {
        let me = self.clone();
        tokio::spawn(async move { me.current(false).await });
    }

    /// One look at whether the pull request changed, for the poller (`poll.rs`). With no
    /// API to ask (not signed in, a host that isn't GitHub), a review opened for a pull request
    /// asks the origin by git whether its head moved. No pull request at all: nothing changed,
    /// and the next look is in five minutes.
    pub async fn watch(&self, w: &mut super::poll::Watch) -> super::poll::Tick {
        let Ok(c) = self.connect().await else {
            return match self.0.forced_pr {
                Some(number) => super::poll::git_tick(&self.0.root, number, w).await,
                None => super::poll::Tick::idle(Duration::from_secs(300)),
            };
        };
        let tick = super::poll::tick(&c.api, &c.repo.owner, &c.repo.name, c.pr.number, w).await;
        // Merged, closed or back to draft: the next state signs in again to see it.
        if tick.state_changed {
            self.reconnect();
        }
        tick
    }

    /// The state read afresh from GitHub, for the poller to send to the pages.
    pub async fn refreshed(&self) -> Arc<State> {
        self.forget_state().await;
        self.current(true).await
    }

    /// Forgets the sign-in and the pull request: the next look signs in again.
    fn reconnect(&self) {
        self.0.epoch.fetch_add(1, Ordering::SeqCst);
    }

    fn epoch(&self) -> u64 {
        self.0.epoch.load(Ordering::SeqCst) + SIGN_INS.load(Ordering::SeqCst)
    }

    async fn forget_state(&self) {
        *self.0.state.lock().await = None;
    }

    /// # Errors
    /// With GitHub's message.
    pub async fn set_resolved(&self, thread: &str, resolved: bool) -> Result<(), String> {
        let c = self.connect().await.map_err(|e| e.to_string())?;
        let mutation = if resolved { RESOLVE } else { UNRESOLVE };
        c.api
            .graphql::<Value>(mutation, json!({ "id": thread }))
            .await
            .map_err(|e| e.to_string())?;
        self.forget_state().await;
        Ok(())
    }

    /// Your viewed marks on the pull request; `None` without a sign-in or a pull request.
    ///
    /// # Errors
    /// When GitHub wasn't reached or didn't answer whole.
    pub async fn marks(&self) -> Result<Option<Marks>, MarksError> {
        let Ok(c) = self.look(false).await? else {
            return Ok(None);
        };
        let state = self.current(false).await;
        // GitHub stopped answering, or the branch changed meanwhile.
        let State::Ready(ready) = &*state else {
            return Err(MarksError::moved());
        };
        if ready.pr.id != c.id {
            return Err(MarksError::moved());
        }
        let (head, files) = fetch_marks(&c).await?;
        Ok(Some(Marks {
            pr: c.id.clone(),
            viewer: c.viewer.clone(),
            head,
            merge_base: ready.pr.merge_base.clone(),
            files,
        }))
    }

    /// Marks at most [`MARKS_AT_ONCE`] files of the pull request `pr` viewed or not, for you.
    ///
    /// # Errors
    /// When GitHub wasn't reached, or refused one of them (the others may be marked).
    pub async fn set_marks(
        &self,
        pr: &str,
        paths: &[String],
        viewed: bool,
    ) -> Result<(), MarksError> {
        let Ok(c) = self.look(false).await? else {
            return Err(MarksError::moved());
        };
        if c.id != pr {
            return Err(MarksError::moved());
        }
        Ok(send_marks(&c, paths, viewed).await?)
    }

    /// Posts `drafts` as one review: what became of each. One on lines nit couldn't check against
    /// the pull request's newest commit stays a draft ([`Posted::unchecked`]).
    ///
    /// # Errors
    /// With GitHub's message.
    pub async fn post_review(
        &self,
        drafts: &[Draft],
        event: ReviewEvent,
        summary: &str,
        single: bool,
        posted: &(dyn Fn(&str) + Sync),
    ) -> Result<Posted, String> {
        let c = self.connect().await.map_err(|e| e.to_string())?;
        let review = Review {
            event,
            summary: summary.to_owned(),
            comments: drafts.iter().map(comment_of).collect(),
        };
        let result = send(&c, &self.0.root, review, single, posted).await;
        self.forget_state().await;
        result.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::api::{error_message, graphql_data, kept, Login};
    use super::post::{post, Mark};
    use super::read::{changed_since, locale_compare, merged_from, parse_time, to_details};
    use super::types::ReviewComment;
    use super::*;
    use nit_app::types::Side;
    use serde::Deserialize;

    #[test]
    fn a_reviewed_pull_request_is_listed_once_its_head_is_past_the_commit_you_reviewed() {
        let pr = |reviewed: Value| {
            json!({
                "number": 7, "title": "Rates", "body": "By region.", "url": "https://github.com/acme/shop/pull/7",
                "isDraft": false, "updatedAt": "2026-11-26T10:00:00Z", "headRefOid": "new",
                "author": { "login": "ada" }, "repository": { "nameWithOwner": "acme/shop" },
                "viewerLatestReview": reviewed,
            })
        };
        let approved = |commit: Value| json!({ "state": "APPROVED", "commit": commit });
        // Still at what you reviewed: nothing to look at again.
        assert_eq!(changed_since(&pr(approved(json!({ "oid": "new" })))), None);
        // No review of yours at all (the search matched by one GitHub no longer returns).
        assert_eq!(changed_since(&pr(Value::Null)), None);
        let moved = changed_since(&pr(approved(json!({ "oid": "old" })))).expect("listed");
        assert_eq!(
            json!(moved),
            json!({
                "repo": "acme/shop", "number": 7, "title": "Rates",
                "url": "https://github.com/acme/shop/pull/7", "author": "ada",
                "updatedAt": "2026-11-26T10:00:00Z", "draft": false, "body": "By region.",
                "yourReview": "APPROVED", "clone": null, "web": null, "review": null,
            })
        );
        // The commit you reviewed was pushed over and is gone.
        assert!(changed_since(&pr(approved(Value::Null))).is_some());
    }

    #[test]
    fn checks_with_dashes_symbols_and_accents_sort_as_locale_compare() {
        // Bun's `localeCompare` order of these: six deploy checks, then one name per kind
        // of character (dashes, a no-break space, symbols, accents, ß).
        let deploys = [
            "Deploy – admin",
            "Deploy – blog",
            "Deploy – blog-us",
            "Deploy – docs",
            "Deploy – shop",
            "Deploy Preview Comments",
        ];
        let more = [
            "a - b", "a – b", "a — b", "a b", "a\u{a0}b", "a_b", "a…b", "a·b", "a’b", "a•b", "a→b",
            "a×b", "a~b", "a$b", "a€b", "a1", "ab", "aB", "aé", "aß", "aZ",
        ];
        for sorted in [&deploys[..], &more[..]] {
            let mut names: Vec<&str> = sorted.iter().rev().copied().collect();
            names.sort_by(|a, b| locale_compare(a, b));
            assert_eq!(names, sorted);
        }
    }

    #[test]
    fn check_names_sort_as_javascripts_locale_compare() {
        // Bun's own `[...names].sort((a, b) => a.localeCompare(b))` of these names.
        let sorted = [
            "_meta",
            "build",
            "Build",
            "build docs",
            "build_docs",
            "build-docs",
            "build.docs",
            "CI / build (macos-latest)",
            "CI / build (ubuntu-latest)",
            "CI / test",
            "ci-lint",
            "codecov/patch",
            "codecov/project",
            "deploy; prod",
            "deploy: prod",
            "e2e",
            "E2E tests",
            "lint",
            "Lint",
            "test (18.x)",
            "test (20.x)",
            "test 2",
            "test10",
            "test2",
            "Website - app",
            "Website – app",
        ];
        let mut names: Vec<&str> = sorted.iter().rev().copied().collect();
        names.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(names, sorted);
    }

    pub(super) type Seen = Arc<std::sync::Mutex<Vec<String>>>;

    /// A stand-in GitHub: each request gets the first reply whose needle its URL and body
    /// contain. Returns the API pointed at it and every request it saw.
    pub(super) async fn github(replies: Vec<(&'static str, u16, Value)>) -> (Api, Seen) {
        let seen: Seen = Arc::default();
        let log = Arc::clone(&seen);
        let replies = Arc::new(replies);
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri, body: String| {
            let (log, replies) = (Arc::clone(&log), Arc::clone(&replies));
            async move {
                let request = format!("{uri} {body}");
                log.lock().unwrap().push(request.clone());
                let (_, status, reply) = replies
                    .iter()
                    .find(|(needle, ..)| request.contains(needle))
                    .unwrap();
                (
                    axum::http::StatusCode::from_u16(*status).unwrap(),
                    axum::Json(reply.clone()),
                )
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (Api::at(&url, &format!("{url}/graphql"), "t"), seen)
    }

    fn ctx(api: Api) -> Ctx {
        Ctx {
            origin: Origin::default(),
            api,
            repo: Remote {
                host: "github.com".into(),
                owner: "o".into(),
                name: "r".into(),
            },
            viewer: "me".into(),
            id: "PR_1".into(),
            pr: PullRequest {
                number: 7,
                title: "t".into(),
                url: "https://github.com/o/r/pull/7".into(),
                state: "OPEN".into(),
                head_sha: "abc".into(),
            },
        }
    }

    fn run(name: &str, status: &str, conclusion: Option<&str>, annotations: &Value) -> Value {
        json!({ "__typename": "CheckRun", "name": name, "status": status, "conclusion": conclusion,
                "detailsUrl": null, "title": null, "annotations": { "nodes": annotations } })
    }

    fn details(contexts: Option<Value>) -> Value {
        let rollup = contexts.map(|nodes| json!({ "contexts": { "nodes": nodes } }));
        json!({ "title": "t", "state": "OPEN", "body": "b", "headRefOid": "abc", "baseRefName": "main", "isDraft": false,
                "createdAt": "2026-11-01T00:00:00Z", "author": null,
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": rollup } }] } })
    }

    #[test]
    fn checks_failures_first_running_next_annotations_keep_their_lines() {
        let lint = json!([{ "path": "src/a.ts", "title": "noUnused", "message": "b is unused", "annotationLevel": "FAILURE",
                            "location": { "start": { "line": 2 }, "end": { "line": 3 } } }]);
        let d = to_details(
            serde_json::from_value(details(Some(json!([
                run("Test", "COMPLETED", Some("SUCCESS"), &json!([])),
                run("Deploy", "COMPLETED", Some("SKIPPED"), &json!([])),
                run("Build", "IN_PROGRESS", None, &json!([])),
                run("Lint", "COMPLETED", Some("FAILURE"), &lint),
                { "__typename": "StatusContext", "context": "ci/legacy", "state": "ERROR", "targetUrl": null, "description": "x" },
            ]))))
            .unwrap(),
        );
        let names: Vec<String> = d
            .checks
            .iter()
            .map(|c| format!("{}:{}", c.name, json!(c.state).as_str().unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                "ci/legacy:failure",
                "Lint:failure",
                "Build:pending",
                "Deploy:neutral",
                "Test:success"
            ]
        );
        assert_eq!(
            json!(d.annotations),
            json!([{ "id": "Lint:0", "check": "Lint", "path": "src/a.ts", "start": 2, "end": 3, "level": "failure",
                     "title": "noUnused", "message": "b is unused" }])
        );
        assert_eq!(d.head_sha, "abc");
        assert_eq!(d.opened_at, Some(1_793_491_200_000));
    }

    #[test]
    fn checks_a_commit_with_no_checks() {
        let d = to_details(serde_json::from_value(details(None)).unwrap());
        assert_eq!(d.checks.len(), 0);
    }

    #[test]
    fn times_read_as_date_parse_does() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2000-03-01T12:30:15Z"), Some(951_913_815_000));
        assert_eq!(parse_time("not a time"), None);
    }

    #[test]
    fn only_the_basics_a_cli_needs_reach_gh() {
        for k in ["PATH", "HOME", "LC_ALL", "HTTPS_PROXY", "SSH_AUTH_SOCK"] {
            assert!(kept(k), "{k}");
        }
        for k in [
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "GH_CONFIG_DIR",
            "ANTHROPIC_BASE_URL",
            "NODE_TLS_REJECT_UNAUTHORIZED",
        ] {
            assert!(!kept(k), "{k}");
        }
    }

    #[test]
    fn a_querys_data_beside_errors_is_kept_and_a_mutations_is_not() {
        #[derive(Deserialize)]
        struct Shape {
            title: String,
            checks: Option<u8>,
        }
        let response = json!({ "data": { "title": "t", "checks": null },
                               "errors": [{ "message": "no checks", "path": ["checks"] }] });
        let kept = graphql_data::<Shape>(response.clone(), true).unwrap();
        assert_eq!((kept.title.as_str(), kept.checks), ("t", None));
        assert!(graphql_data::<Value>(response, false).is_err());
        let unreadable = json!({ "data": { "title": null }, "errors": [{ "message": "x" }] });
        assert!(graphql_data::<Shape>(unreadable, true).is_err());
    }

    #[test]
    fn errors_are_in_githubs_own_words() {
        let e = graphql_data::<Value>(
            json!({ "errors": [{ "message": "a" }, { "message": "b" }] }),
            true,
        )
        .unwrap_err();
        assert_eq!(e.to_string(), "a; b");
        assert_eq!(
            error_message(
                r#"{"message":"Not Found","documentation_url":"https://docs.github.com/rest"}"#
            ),
            "Not Found - https://docs.github.com/rest"
        );
        assert_eq!(
            error_message(r#"{"message":"Validation Failed","errors":[{"code":"invalid"}]}"#),
            r#"Validation Failed: {"code":"invalid"}"#
        );
        assert_eq!(error_message("Bad Gateway"), "Bad Gateway");
    }

    #[test]
    fn drafts_become_comments_with_suggestions_and_ranges() {
        let draft: Draft = serde_json::from_value(json!({
            "id": "d", "path": "a.ts", "side": "additions", "start": 3, "end": 5, "body": " fix ",
            "suggestion": "x", "anchor": [], "replyTo": ""
        }))
        .unwrap();
        let c = comment_of(&draft);
        assert_eq!((c.line, c.start_line, c.reply_to), (Some(5), Some(3), None));
        assert_eq!(c.body, "fix\n\n```suggestion\nx\n```");
        // A suggestion with a fence of its own (the lines are Markdown) gets a longer one, so
        // its own doesn't close the block.
        let fenced = comment_of(&Draft {
            replies: Vec::new(),
            suggestion: Some("```sh\nnit\n```".into()),
            ..draft.clone()
        });
        assert_eq!(fenced.body, "fix\n\n````suggestion\n```sh\nnit\n```\n````");
        let file = comment_of(&Draft {
            replies: Vec::new(),
            start: 0,
            end: 0,
            suggestion: None,
            ..draft
        });
        assert_eq!(
            (file.line, file.start_line, file.body.as_str()),
            (None, None, " fix ")
        );
    }

    #[tokio::test]
    async fn finds_the_open_pull_request_for_a_branch() {
        let (api, seen) = github(vec![
            ("head=o%3Afeature", 200, json!([{ "number": 12 }])),
            ("pulls", 200, json!([])),
        ])
        .await;
        assert_eq!(
            find_pr(&api, "o", "r", "feature", "abc", None)
                .await
                .unwrap(),
            Some(12)
        );
        assert_eq!(
            find_pr(&api, "o", "r", "other", "abc", None).await.unwrap(),
            None
        );
        assert!(seen.lock().unwrap()[0]
            .starts_with("/repos/o/r/pulls?head=o%3Afeature&state=open&per_page=1"));
        let (api, _) = github(vec![("", 404, json!({ "message": "Not Found" }))]).await;
        match find_pr(&api, "o", "r", "feature", "abc", None).await {
            Err(ApiError::Http {
                status: 404,
                message,
            }) => assert_eq!(message, "Not Found"),
            other => panic!("{other:?}"),
        }
    }

    /// A merged pull request's review said what merging main into it would break.
    #[tokio::test]
    async fn a_merged_pull_request_is_still_its_branchs_until_the_branch_has_new_commits() {
        let past = json!([
            { "number": 3, "head": { "label": "o:feat" } },
            { "number": 9, "head": { "label": "O:feat" } },
            { "number": 11, "head": { "label": "fork:feat" } },
            { "number": 12, "head": { "label": "o:other" } },
        ]);
        let unknown = json!({ "message": "No commit found for SHA: new" });
        let (api, _) = github(vec![
            ("/pulls?head=", 200, json!([])),
            ("/commits/merged/pulls", 200, past),
            ("/commits/new/pulls", 422, unknown),
            ("/commits/broken/pulls", 500, json!({ "message": "Oops" })),
        ])
        .await;
        let find = |at| find_pr(&api, "o", "r", "feat", at, None);
        // The latest from this branch, not a fork's of the same name.
        assert_eq!(find("merged").await.unwrap(), Some(9));
        assert_eq!(find("new").await.unwrap(), None);
        assert_eq!(find("").await.unwrap(), None);
        assert!(find("broken").await.is_err());
    }

    /// A review's saved pull request (#2319, merged) attached to its worktree after the worktree
    /// moved to another branch: a pull request whose head isn't the branch is never the review's.
    #[tokio::test]
    async fn a_named_pull_request_attaches_only_to_its_own_branch() {
        let (api, _) = github(vec![
            (
                "/pulls/2319",
                200,
                json!({ "number": 2319, "state": "closed", "head": { "ref": "fix/old" } }),
            ),
            (
                "/pulls/7",
                200,
                json!({ "number": 7, "state": "open", "head": { "ref": "fork-branch" } }),
            ),
            (
                "head=o%3Aada%2Frate-limit",
                200,
                json!([{ "number": 2330 }]),
            ),
            ("head=o%3Afix%2Fold", 200, json!([])),
            ("pulls", 200, json!([])),
        ])
        .await;
        // Its own branch: the one named.
        assert_eq!(
            find_pr(&api, "o", "r", "fix/old", "abc", Some(2319))
                .await
                .unwrap(),
            Some(2319)
        );
        // The worktree moved on: the branch's own open pull request, or none.
        assert_eq!(
            find_pr(&api, "o", "r", "ada/rate-limit", "abc", Some(2319))
                .await
                .unwrap(),
            Some(2330)
        );
        assert_eq!(
            find_pr(&api, "o", "r", "other", "abc", Some(2319))
                .await
                .unwrap(),
            None
        );
        // A fork's pull request is checked out as pr-<number>.
        assert_eq!(
            find_pr(&api, "o", "r", "pr-7", "abc", Some(7))
                .await
                .unwrap(),
            Some(7)
        );
    }

    #[test]
    fn a_connection_made_for_another_branch_does_not_stand() {
        let now = Instant::now();
        let no_pr: Connection = Err(NoConnection::NoPullRequest("feat".into()));
        let kept = Kept {
            epoch: 0,
            at: now,
            branch: "fix/old".to_owned(),
            value: no_pr,
        };
        assert!(standing(Some(&kept), 0, "fix/old", false).is_some());
        assert!(standing(Some(&kept), 0, "ada/rate-limit", false).is_none());
    }

    #[tokio::test]
    async fn a_thread_with_more_than_a_page_of_comments_has_them_all() {
        let comment = |id: &str| json!({ "id": id, "body": "b", "createdAt": "2026-11-01T00:00:00Z", "url": "u", "author": null });
        let comments = |next: bool, cursor: &str, id: &str| json!({ "pageInfo": { "hasNextPage": next, "endCursor": cursor }, "nodes": [comment(id)] });
        let thread = json!({ "id": "T1", "isResolved": false, "isOutdated": false, "path": "a.ts",
            "line": 1, "startLine": null, "diffSide": "RIGHT", "subjectType": "LINE",
            "comments": comments(true, "k1", "c1") });
        let (api, _) = github(vec![
            (
                r#""cursor":"k2""#,
                200,
                json!({ "data": { "node": { "comments": comments(false, "k3", "c3") } } }),
            ),
            (
                r#""cursor":"k1""#,
                200,
                json!({ "data": { "node": { "comments": comments(true, "k2", "c2") } } }),
            ),
            (
                "reviewThreads",
                200,
                json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [thread] } } } } }),
            ),
        ])
        .await;
        let threads = fetch_threads(&api, "o", "r", 7).await.unwrap();
        let ids: Vec<_> = threads[0].comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c1", "c2", "c3"]);
    }

    #[tokio::test]
    async fn your_viewed_marks_are_read_across_pages_and_set_in_one_call() {
        let page = |head: &str, next: bool, cursor: &str, files: Value| {
            json!({ "data": { "repository": { "pullRequest": { "headRefOid": head, "files": {
                "pageInfo": { "hasNextPage": next, "endCursor": cursor }, "nodes": files } } } } })
        };
        let file = |path: &str, state: &str| json!({ "path": path, "viewerViewedState": state });
        let (api, seen) = github(vec![
            ("markFileAsViewed", 200, json!({ "data": { "m0": {} } })),
            (
                r#""cursor":"k1""#,
                200,
                page("abc", false, "k2", json!([file("c.ts", "DISMISSED")])),
            ),
            (
                "viewerViewedState",
                200,
                page(
                    "abc",
                    true,
                    "k1",
                    json!([file("a.ts", "VIEWED"), file("b.ts", "UNVIEWED"), null]),
                ),
            ),
        ])
        .await;
        let c = ctx(api);
        let (head, files) = fetch_marks(&c).await.unwrap();
        assert_eq!(head, "abc");
        let files: Vec<_> = files.iter().map(|(p, m)| (p.as_str(), *m)).collect();
        assert_eq!(
            files,
            [
                ("a.ts", Mark::Viewed),
                ("b.ts", Mark::Unviewed),
                ("c.ts", Mark::Dismissed)
            ]
        );
        let paths = ["a.ts".to_owned(), "dir/\"b\".ts".to_owned()];
        send_marks(&c, &paths, true).await.unwrap();
        send_marks(&c, &paths[..1], false).await.unwrap();
        let seen = seen.lock().unwrap();
        let [on, off] = &seen[2..] else { panic!() };
        // The paths go as variables, never into the query.
        assert!(on.contains(r"m1: markFileAsViewed(input: { pullRequestId: $pr, path: $p1 })"));
        assert!(on.contains(r#""p1":"dir/\"b\".ts""#) && on.contains(r#""pr":"PR_1""#));
        assert!(off.contains("m0: unmarkFileAsViewed(") && !off.contains("p1"));
    }

    #[tokio::test]
    async fn marks_read_while_the_pull_request_moved_are_no_answer() {
        let page = |head: &str| {
            json!({ "data": { "repository": { "pullRequest": { "headRefOid": head, "files": {
                "pageInfo": { "hasNextPage": true, "endCursor": "k1" }, "nodes": [] } } } } })
        };
        let (api, _) = github(vec![
            (r#""cursor":"k1""#, 200, page("def")),
            ("viewerViewedState", 200, page("abc")),
        ])
        .await;
        let failed = MarksError::from(fetch_marks(&ctx(api)).await.unwrap_err());
        assert!(!failed.refused, "{failed:?}");
        let refused = |e: ApiError| MarksError::from(e).refused;
        let http = |status, message: &str| ApiError::Http {
            status,
            message: message.into(),
        };
        assert!(refused(http(403, "Resource not accessible")));
        assert!(refused(ApiError::Graphql("not accessible".into())));
        let each_alike: Result<Value, _> = graphql_data(
            json!({ "errors": [{ "message": "no access" }, { "message": "no access" }] }),
            false,
        );
        assert_eq!(
            MarksError::from(each_alike.unwrap_err()).message,
            "no access"
        );
        assert!(!refused(http(
            403,
            "You have exceeded a secondary rate limit"
        )));
        assert!(!refused(http(500, "error sending request")));
    }

    #[tokio::test]
    async fn state_has_threads_across_pages_details_and_the_checkout() {
        let thread = |id: &str, side: &str, subject: &str| {
            json!({ "id": id, "isResolved": false, "isOutdated": true, "path": "a.ts", "line": null, "startLine": null,
                    "diffSide": side, "subjectType": subject, "comments": { "nodes": [null,
                    { "id": "c", "body": "hm", "createdAt": "2026-11-01T00:00:00Z", "url": "u", "author": null }] } })
        };
        let page = |next: bool, cursor: Option<&str>, t: Value| {
            json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": next, "endCursor": cursor }, "nodes": [t] } } } } })
        };
        let (api, seen) = github(vec![
            (
                r#""cursor":"c1""#,
                200,
                page(false, Some("c2"), thread("T2", "RIGHT", "LINE")),
            ),
            (
                "reviewThreads",
                200,
                page(true, Some("c1"), thread("T1", "LEFT", "FILE")),
            ),
            (
                "statusCheckRollup",
                200,
                json!({ "data": { "repository": { "pullRequest": details(None) } } }),
            ),
        ])
        .await;
        let repo = crate::git::tests::repo();
        let ready = ready_state(&ctx(api), repo.path()).await.unwrap();
        let state = serde_json::to_value(State::Ready(Box::new(ready))).unwrap();
        assert_eq!(state["status"], "ready");
        assert_eq!(
            state["pr"],
            json!({ "id": "PR_1", "number": 7, "title": "t", "url": "https://github.com/o/r/pull/7", "state": "OPEN", "headSha": "abc",
                    "base": "origin/main", "mergeBase": null })
        );
        assert_eq!(
            state["threads"][0],
            json!({ "id": "T1", "path": "a.ts", "side": "deletions", "line": null, "startLine": null, "subject": "file",
                    "resolved": false, "outdated": true,
                    "comments": [{ "id": "c", "author": "ghost", "avatar": null, "body": "hm", "createdAt": "2026-11-01T00:00:00Z", "url": "u" }] })
        );
        assert_eq!(
            (
                state["threads"][1]["side"].as_str(),
                state["threads"][1]["subject"].as_str()
            ),
            (Some("additions"), Some("line"))
        );
        assert_eq!(state["threads"].as_array().unwrap().len(), 2);
        assert_eq!(
            (
                state["viewer"].as_str(),
                state["body"].as_str(),
                state["openedAt"].as_i64()
            ),
            (Some("me"), Some("b"), Some(1_793_491_200_000))
        );
        assert_eq!(
            state["local"]["headSha"],
            crate::git::tests::git(repo.path(), &["rev-parse", "HEAD"]).trim()
        );
        assert_eq!(state["local"]["dirty"], false);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn merged_pull_requests_come_with_their_threads_most_recent_first() {
        let threads = |id: &str| {
            json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [
                { "id": id, "isResolved": true, "isOutdated": true, "path": "a.ts", "line": 3, "startLine": null,
                  "diffSide": "RIGHT", "subjectType": "LINE", "comments": { "nodes": [
                  { "id": "c", "body": "Page this read.", "createdAt": "2026-11-01T00:00:00Z", "url": "u",
                    "author": { "login": "bot", "avatarUrl": "a" } }] } }] } } } } })
        };
        let (api, seen) = github(vec![
            (
                "search",
                200,
                json!({ "data": { "search": { "nodes": [
                    { "number": 9, "title": "b", "url": "https://github.com/o/r/pull/9" },
                    { "number": 8, "title": "a", "url": "https://github.com/o/r/pull/8" }] } } }),
            ),
            (r#""number":9"#, 200, threads("T9")),
            (r#""number":8"#, 200, threads("T8")),
        ])
        .await;
        let repo = Remote {
            host: "github.com".into(),
            owner: "o".into(),
            name: "r".into(),
        };
        let merged = merged_from(&api, &repo, 50, Some("2026-11-01"))
            .await
            .unwrap();
        let got: Vec<(u64, &str, &str)> = merged
            .iter()
            .map(|m| {
                (
                    m.number,
                    m.threads[0].id.as_str(),
                    m.threads[0].comments[0].body.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [(9, "T9", "Page this read."), (8, "T8", "Page this read.")]
        );
        assert!(seen.lock().unwrap()[0].contains("is:merged sort:updated-desc merged:<2026-11-01"));
    }

    #[tokio::test]
    async fn a_pending_review_github_errors_on_is_not_taken_as_none() {
        let (api, seen) = github(vec![
            (
                "reviews(first: 1",
                200,
                json!({ "data": { "repository": { "pullRequest": { "reviews": null } } },
                        "errors": [{ "message": "Something went wrong", "path": ["repository", "pullRequest", "reviews"] }] }),
            ),
            ("", 200, json!({ "data": {} })),
        ])
        .await;
        let review = Review {
            event: ReviewEvent::Comment,
            summary: "s".into(),
            comments: vec![],
        };
        let r = post(&ctx(api), &review, false, None, &|_| {}).await;
        assert!(matches!(r, Err(ApiError::Graphql(_))), "{r:?}");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "nothing written after it: {seen:?}");
    }

    #[tokio::test]
    async fn a_review_posts_what_github_takes_and_says_what_it_did_not() {
        let ok = |data: Value| (200, json!({ "data": data }));
        let fails = |message: &str| (200, json!({ "errors": [{ "message": message }] }));
        let reply = |needle: &'static str, (status, body): (u16, Value)| (needle, status, body);
        let (api, seen) = github(vec![
            reply("reviews(first: 1", ok(json!({ "repository": { "pullRequest": { "reviews": { "nodes": [] } } } }))),
            reply("addPullRequestReview(input", ok(json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_1" } } }))),
            reply(r#""path":"c.ts""#, fails("Something went wrong")),
            reply(r#""subjectType":"LINE""#, fails("Pull request review thread line must be part of the diff")),
            reply("addPullRequestReviewThreadReply", ok(json!({ "addPullRequestReviewThreadReply": { "comment": { "id": "C" } } }))),
            reply("addPullRequestReviewThread(input", ok(json!({ "addPullRequestReviewThread": { "thread": { "id": "T" } } }))),
            reply("submitPullRequestReview", ok(json!({ "submitPullRequestReview": { "pullRequestReview": { "url": "https://github.com/o/r/pull/7#r" } } }))),
        ])
        .await;
        let comment = |id: &str,
                       path: &str,
                       line: Option<u32>,
                       start_line: Option<u32>,
                       reply_to: Option<&str>| ReviewComment {
            id: id.into(),
            path: path.into(),
            side: Side::Additions,
            line,
            start_line,
            body: "b".into(),
            reply_to: reply_to.map(Into::into),
        };
        let review = Review {
            event: ReviewEvent::Approve,
            summary: "  Looks good ".into(),
            comments: vec![
                comment("lines", "a.ts", Some(5), Some(3), None),
                comment("file", "b.ts", None, None, None),
                comment("reply", "a.ts", Some(1), None, Some("PRRT_1")),
                comment("broken", "c.ts", Some(2), None, None),
            ],
        };
        // Each comment GitHub took is told as it is taken, the one it refused never.
        let told = std::sync::Mutex::new(Vec::new());
        let mut r = post(&ctx(api), &review, false, None, &|id| {
            told.lock().unwrap().push(id.to_owned());
        })
        .await
        .unwrap();
        r.posted.sort();
        assert_eq!(r.posted, ["file", "lines", "reply"]);
        let mut told = told.into_inner().unwrap();
        told.sort();
        assert_eq!(told, r.posted);
        assert_eq!(r.as_file_comments, ["lines"]);
        assert_eq!(
            json!(r.failed),
            json!([{ "id": "broken", "error": "Something went wrong" }])
        );
        assert_eq!(r.url.as_deref(), Some("https://github.com/o/r/pull/7#r"));
        let seen = seen.lock().unwrap();
        let sent = |needle: &str| {
            seen.iter()
                .find(|s| s.contains(needle))
                .unwrap()
                .split_once(' ')
                .unwrap()
                .1
                .to_owned()
        };
        let body = |s: String| serde_json::from_str::<Value>(&s).unwrap()["variables"].clone();
        assert_eq!(body(sent("reviews(first: 1"))["author"], "me");
        assert_eq!(
            body(sent("addPullRequestReview(input")),
            json!({ "pr": "PR_1", "commit": null })
        );
        assert_eq!(
            body(sent(r#""startLine":3"#))["input"],
            json!({ "pullRequestReviewId": "PRR_1", "path": "a.ts", "body": "b", "line": 5, "side": "RIGHT",
                    "startLine": 3, "startSide": "RIGHT", "subjectType": "LINE" })
        );
        assert!(seen.iter().any(|s| s.contains("**Lines 3–5:** b")));
        assert_eq!(
            body(sent("submitPullRequestReview")),
            json!({ "review": "PRR_1", "event": "APPROVE", "body": "Looks good" })
        );
    }

    #[tokio::test]
    async fn a_reason_for_no_connection_stands_for_a_while_and_a_sign_in_until_told() {
        let (api, _) = github(Vec::new()).await;
        let now = Instant::now();
        let signed_in: Connection = Ok(Arc::new(ctx(api)));
        let no_pr: Connection = Err(NoConnection::NoPullRequest("feat".into()));
        let stands = |kept: &(u64, Instant, Connection), epoch, afresh| {
            let (epoch_made, at, value) = kept.clone();
            let kept = Kept {
                epoch: epoch_made,
                at,
                branch: "feat".to_owned(),
                value,
            };
            standing(Some(&kept), epoch, "feat", afresh).is_some()
        };
        // "No pull request" is true until one is opened: looked at again after a while, and at
        // once when the page asks afresh.
        assert!(stands(&(0, now, no_pr.clone()), 0, false));
        assert!(!stands(&(0, now, no_pr.clone()), 0, true));
        let long_ago = now.checked_sub(STANDS_FOR * 2).unwrap();
        assert!(!stands(&(0, long_ago, no_pr), 0, false));
        // A sign-in stands however old, until `reconnect` starts a new epoch.
        assert!(stands(&(0, long_ago, signed_in.clone()), 0, true));
        assert!(!stands(&(0, now, signed_in), 1, false));
        // A merged one stands only a while: the branch can open another.
        let (api, _) = github(Vec::new()).await;
        let mut merged = ctx(api);
        merged.pr.state = "MERGED".into();
        let merged: Connection = Ok(Arc::new(merged));
        assert!(stands(&(0, now, merged.clone()), 0, false));
        assert!(!stands(&(0, now, merged.clone()), 0, true));
        assert!(!stands(&(0, long_ago, merged), 0, false));
        assert!(standing(None, 0, "feat", false).is_none());
    }

    #[tokio::test]
    async fn a_call_github_never_answers_fails_and_does_not_wait_for_ever() {
        // Takes the connection and says nothing, as a line gone quiet does.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        let wait = Duration::from_millis(200);
        let api = Api::within(&url, &format!("{url}/graphql"), "t", wait);
        let asked = Instant::now();
        assert!(api.get::<Value>("/user", &[]).await.is_err());
        assert!(api.poll("/repos/o/r/pulls/7", None).await.is_err());
        assert!(asked.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_review_github_would_not_submit_keeps_its_comments_and_is_not_added_twice() {
        let ok = |data: Value| (200, json!({ "data": data }));
        let reply = |needle: &'static str, (status, body): (u16, Value)| (needle, status, body);
        let thread = || {
            reply(
                "addPullRequestReviewThread(input",
                ok(json!({ "addPullRequestReviewThread": { "thread": { "id": "T" } } })),
            )
        };
        let comment = ReviewComment {
            id: "a".into(),
            path: "a.ts".into(),
            side: Side::Additions,
            line: Some(5),
            start_line: None,
            body: "b".into(),
            reply_to: None,
        };
        // Approving your own pull request: the comment goes up, the verdict is refused.
        let (api, _) = github(vec![
            reply(
                "reviews(first: 1",
                ok(json!({ "repository": { "pullRequest": { "reviews": { "nodes": [] } } } })),
            ),
            reply(
                "addPullRequestReview(input",
                ok(json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_1" } } })),
            ),
            thread(),
            reply(
                "submitPullRequestReview",
                (
                    200,
                    json!({ "errors": [{ "message": "Can not approve your own pull request" }] }),
                ),
            ),
        ])
        .await;
        let review = Review {
            event: ReviewEvent::Approve,
            summary: String::new(),
            comments: vec![comment],
        };
        let r = post(&ctx(api), &review, false, None, &|_| {})
            .await
            .unwrap();
        assert_eq!(
            r.posted,
            ["a"],
            "it is in the pending review: not a draft any more"
        );
        assert!(r
            .submit_error
            .as_deref()
            .is_some_and(|e| e.contains("Can not approve")));
        assert_eq!(r.url, None);

        // Posting again with another verdict submits that pending review, and adds nothing.
        let (api, seen) = github(vec![
            reply("reviews(first: 1", ok(json!({ "repository": { "pullRequest": { "reviews": { "nodes": [
                { "id": "PRR_1", "comments": { "totalCount": 1 } }
            ] } } } }))),
            thread(),
            reply("submitPullRequestReview", ok(json!({ "submitPullRequestReview": { "pullRequestReview": { "url": "https://github.com/o/r/pull/7#r" } } }))),
        ])
        .await;
        let again = Review {
            event: ReviewEvent::Comment,
            summary: String::new(),
            comments: Vec::new(),
        };
        let r = post(&ctx(api), &again, false, None, &|_| {}).await.unwrap();
        assert_eq!(r.url.as_deref(), Some("https://github.com/o/r/pull/7#r"));
        assert_eq!(r.submit_error, None);
        let seen = seen.lock().unwrap();
        assert!(!seen
            .iter()
            .any(|s| s.contains("addPullRequestReviewThread(input")));
        assert!(seen.iter().any(|s| s.contains(r#""review":"PRR_1""#)));
    }

    #[tokio::test]
    async fn a_single_comment_posts_at_once_and_never_publishes_a_pending_review_with_it() {
        let ok = |data: Value| (200, json!({ "data": data }));
        let reply = |needle: &'static str, (status, body): (u16, Value)| (needle, status, body);
        let pending = |count: u64| {
            let nodes = if count == 0 {
                json!([])
            } else {
                json!([{ "id": "PRR_9", "comments": { "totalCount": count } }])
            };
            reply(
                "reviews(first: 1",
                ok(json!({ "repository": { "pullRequest": { "reviews": { "nodes": nodes } } } })),
            )
        };
        let one = Review {
            event: ReviewEvent::Comment,
            summary: String::new(),
            comments: vec![ReviewComment {
                id: "a".into(),
                path: "a.ts".into(),
                side: Side::Additions,
                line: Some(5),
                start_line: None,
                body: "b".into(),
                reply_to: None,
            }],
        };
        let (api, seen) = github(vec![
            pending(0),
            reply("addPullRequestReview(input", ok(json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_1" } } }))),
            reply("addPullRequestReviewThread(input", ok(json!({ "addPullRequestReviewThread": { "thread": { "id": "T" } } }))),
            reply("submitPullRequestReview", ok(json!({ "submitPullRequestReview": { "pullRequestReview": { "url": "https://github.com/o/r/pull/7#c" } } }))),
        ])
        .await;
        let r = post(&ctx(api), &one, true, None, &|_| {}).await.unwrap();
        assert_eq!(r.posted, ["a"]);
        assert_eq!(r.url.as_deref(), Some("https://github.com/o/r/pull/7#c"));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains(r#""event":"COMMENT""#)));

        // Comments wait in a pending review (from GitHub's page): submitting would publish them.
        let (api, seen) = github(vec![pending(2), ("", 200, json!({ "data": {} }))]).await;
        let r = post(&ctx(api), &one, true, None, &|_| {}).await;
        assert!(
            matches!(&r, Err(e) if e.to_string().contains("pending review on GitHub with 2 comments")),
            "{r:?}"
        );
        assert_eq!(seen.lock().unwrap().len(), 1, "nothing written");
    }

    /// A pull request whose head moved past this clone: `up` is its origin, where pull request 7's
    /// head has a line put above the three of `a.txt` the clone has. The clone's fetch fails, as it
    /// does when git's sign-in to the origin expired, until `fetch_works`.
    struct Moved {
        up: tempfile::TempDir,
        work: tempfile::TempDir,
        /// The clone's commit, and the pull request's head on GitHub.
        here: String,
        head: String,
    }

    impl Moved {
        fn new() -> Self {
            use crate::git::tests::{git, repo};
            let up = repo();
            let commit = |text: &str, message: &str| {
                std::fs::write(up.path().join("a.txt"), text).unwrap();
                git(up.path(), &["commit", "-qam", message]);
                git(up.path(), &["rev-parse", "HEAD"]).trim().to_owned()
            };
            let here = commit("one\ntwo\nthree\n", "three lines");
            let work = tempfile::tempdir().unwrap();
            let from = up.path().to_str().unwrap();
            git(work.path(), &["clone", "-q", from, "."]);
            let head = commit("zero\none\ntwo\nthree\n", "a line above");
            git(up.path(), &["update-ref", "refs/pull/7/head", &head]);
            git(
                work.path(),
                &["remote", "set-url", "origin", "/nowhere/nit-test"],
            );
            Self {
                up,
                work,
                here,
                head,
            }
        }

        fn fetch_works(&self) {
            let from = self.up.path().to_str().unwrap();
            crate::git::tests::git(self.work.path(), &["remote", "set-url", "origin", from]);
        }
    }

    /// GitHub, saying the pull request is at `head`, and taking whatever is posted.
    async fn taking(head: &str) -> (Api, Seen) {
        let ok = |data: Value| json!({ "data": data });
        github(vec![
            ("viewer { login }", 200, ok(json!({ "viewer": { "login": "me" }, "repository": { "pullRequest": {
                "id": "PR_1", "number": 7, "title": "t", "url": "u", "state": "OPEN", "headRefOid": head } } }))),
            ("reviews(first: 1", 200, ok(json!({ "repository": { "pullRequest": { "reviews": { "nodes": [] } } } }))),
            ("addPullRequestReview(input", 200, ok(json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_1" } } }))),
            ("addPullRequestReviewThreadReply", 200, ok(json!({ "addPullRequestReviewThreadReply": { "comment": { "id": "C" } } }))),
            ("addPullRequestReviewThread(input", 200, ok(json!({ "addPullRequestReviewThread": { "thread": { "id": "T" } } }))),
            ("submitPullRequestReview", 200, ok(json!({ "submitPullRequestReview": { "pullRequestReview": { "url": "https://github.com/o/r/pull/7#r" } } }))),
        ])
        .await
    }

    /// A comment on `three` (line 3 here), one on a removed line, one on the file and a reply; each
    /// says its own id, to be found in what was sent.
    fn four_comments() -> Vec<ReviewComment> {
        let comment = |id: &str, side, line, reply_to: Option<&str>| ReviewComment {
            id: id.into(),
            path: "a.txt".into(),
            side,
            line,
            start_line: None,
            body: id.into(),
            reply_to: reply_to.map(Into::into),
        };
        vec![
            comment("line", Side::Additions, Some(3), None),
            comment("removed", Side::Deletions, Some(1), None),
            comment("file", Side::Additions, None, None),
            comment("reply", Side::Additions, Some(1), Some("PRRT_1")),
        ]
    }

    fn reviewing(comments: Vec<ReviewComment>) -> Review {
        Review {
            event: ReviewEvent::Comment,
            summary: String::new(),
            comments,
        }
    }

    fn sorted(mut ids: Vec<String>) -> Vec<String> {
        ids.sort();
        ids
    }

    /// The variables of the one request `needle` is in.
    fn variables(seen: &[String], needle: &str) -> Value {
        let found: Vec<&String> = seen.iter().filter(|s| s.contains(needle)).collect();
        assert_eq!(found.len(), 1, "{needle} in {seen:?}");
        let body = found[0].split_once(' ').unwrap().1;
        serde_json::from_str::<Value>(body).unwrap()["variables"].clone()
    }

    #[tokio::test]
    async fn comments_on_lines_stay_drafts_when_the_moved_head_cannot_be_fetched() {
        let pr = Moved::new();
        let (api, seen) = taking(&pr.head).await;
        let r = send(
            &ctx(api),
            pr.work.path(),
            reviewing(four_comments()),
            false,
            &|_| {},
        )
        .await
        .unwrap();
        assert_eq!(sorted(r.posted), ["file", "reply"]);
        assert_eq!(r.failed, []);
        let unchecked: Vec<String> = r.unchecked.iter().map(|u| u.id.clone()).collect();
        assert_eq!(sorted(unchecked), ["line", "removed"]);
        let short = &pr.head[..7];
        assert!(
            r.unchecked.iter().all(|u| u.error
                == format!("nit couldn't fetch the pull request's newest commit, {short}, so it couldn't check this comment's lines against it.")),
            "{:?}",
            r.unchecked
        );
        let seen = seen.lock().unwrap();
        assert!(
            !seen.iter().any(|s| s.contains(r#""subjectType":"LINE""#)),
            "no line number went: {seen:?}"
        );
        assert_eq!(
            variables(&seen, r#""body":"file""#)["input"]["subjectType"],
            "FILE"
        );
        // The review is on the commit GitHub said, whatever comes after.
        assert_eq!(
            variables(&seen, "addPullRequestReview(input")["commit"],
            json!(pr.head)
        );
    }

    #[tokio::test]
    async fn every_comment_goes_when_the_pull_request_is_where_this_clone_is() {
        let pr = Moved::new();
        let (api, seen) = taking(&pr.here).await;
        let r = send(
            &ctx(api),
            pr.work.path(),
            reviewing(four_comments()),
            false,
            &|_| {},
        )
        .await
        .unwrap();
        assert_eq!(sorted(r.posted), ["file", "line", "removed", "reply"]);
        assert_eq!((r.failed, r.unchecked), (vec![], vec![]));
        let seen = seen.lock().unwrap();
        let line = variables(&seen, r#""body":"line""#)["input"].clone();
        assert_eq!((&line["line"], &line["side"]), (&json!(3), &json!("RIGHT")));
        let removed = variables(&seen, r#""body":"removed""#)["input"].clone();
        assert_eq!(
            (&removed["line"], &removed["side"]),
            (&json!(1), &json!("LEFT"))
        );
        assert_eq!(
            variables(&seen, "addPullRequestReview(input")["commit"],
            json!(pr.here)
        );
    }

    #[tokio::test]
    async fn the_drafts_kept_back_go_once_the_head_is_fetched_and_nothing_goes_twice() {
        let pr = Moved::new();
        let (api, seen) = taking(&pr.head).await;
        let c = ctx(api);
        let comments = four_comments();
        let first = send(
            &c,
            pr.work.path(),
            reviewing(comments.clone()),
            false,
            &|_| {},
        )
        .await
        .unwrap();
        // What the server does with the answer: a posted draft is gone, the rest are still drafts.
        let left: Vec<ReviewComment> = comments
            .into_iter()
            .filter(|d| !first.posted.contains(&d.id))
            .collect();
        let sent_first = seen.lock().unwrap().len();

        pr.fetch_works();
        let again = send(&c, pr.work.path(), reviewing(left), false, &|_| {})
            .await
            .unwrap();
        assert_eq!(sorted(again.posted), ["line", "removed"]);
        assert_eq!((again.failed, again.unchecked), (vec![], vec![]));
        let seen = seen.lock().unwrap();
        // `three` is line 4 in the head: the line above it moved it down.
        let line = variables(&seen[sent_first..], r#""body":"line""#)["input"].clone();
        assert_eq!(line["line"], 4);
        for id in ["line", "removed", "file", "reply"] {
            let body = format!(r#""body":"{id}""#);
            let times = seen.iter().filter(|s| s.contains(&body)).count();
            assert_eq!(times, 1, "{id} went {times} times: {seen:?}");
        }
    }

    #[test]
    fn your_last_submitted_review_and_the_decision_are_read() {
        let mut d = details(None);
        d["reviewDecision"] = json!("CHANGES_REQUESTED");
        d["mine"] = json!({ "nodes": [
            null,
            { "state": "APPROVED", "submittedAt": "2026-11-01T00:00:00Z", "url": "u" },
        ] });
        let d = to_details(serde_json::from_value(d).unwrap());
        assert_eq!(d.decision.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(
            json!(d.my_review),
            json!({ "state": "APPROVED", "at": 1_793_491_200_000_i64, "url": "u" })
        );
        // No review of yours, and a reply from before these fields existed: neither is there.
        let mut none = details(None);
        none["mine"] = json!({ "nodes": [] });
        assert!(to_details(serde_json::from_value(none).unwrap())
            .my_review
            .is_none());
        let old = to_details(serde_json::from_value(details(None)).unwrap());
        assert!(old.decision.is_none() && old.my_review.is_none());
    }

    #[test]
    fn only_a_missing_sign_in_is_said_to_need_one() {
        let unavailable =
            |why: NoConnection| serde_json::to_value(State::unavailable(&why)).unwrap();
        let signed_out = unavailable(without_api(NoApi::SignedOut));
        assert_eq!(signed_out["status"], "unavailable");
        assert_eq!(signed_out["signedOut"], true);
        assert!(signed_out["reason"]
            .as_str()
            .unwrap()
            .starts_with("Not signed in to GitHub."));
        assert_eq!(signed_out["unanswered"], false);
        // GitLab has no sign-in nit could use, and a pull request that isn't there needs none.
        assert_eq!(
            unavailable(without_api(NoApi::Elsewhere {
                runs: Host::GitLab,
                host: "gitlab.com".into()
            }))["signedOut"],
            false
        );
        assert_eq!(
            unavailable(NoConnection::NoPullRequest("main".into())),
            json!({ "status": "unavailable", "reason": "No pull request for main.", "signedOut": false, "unanswered": false })
        );
        let unanswered = State::unanswered(&ApiError::Refused("rate limit exceeded".into()));
        let unanswered = serde_json::to_value(unanswered).unwrap();
        assert_eq!(
            (&unanswered["signedOut"], &unanswered["unanswered"]),
            (&json!(false), &json!(true))
        );
    }

    /// Reads a real, public pull request with your `gh` token, to check the queries against
    /// GitHub's schema. Read-only. `cargo test -p nit-repo -- --ignored real_github`
    #[tokio::test]
    #[ignore = "calls github.com"]
    async fn real_github_reads_a_pull_request() {
        // Straight from gh: the keychain is not ours to read in a test.
        let gh = std::process::Command::new("gh")
            .args(["auth", "token"])
            .output()
            .unwrap();
        let token = String::from_utf8(gh.stdout).unwrap().trim().to_owned();
        let api = Api::new("github.com", &token);
        let (viewer, id, pr) = pull_request(&api, "octocat", "Hello-World", 1)
            .await
            .unwrap();
        assert_ne!(viewer.len(), 0);
        assert_ne!(id.len(), 0);
        assert_eq!(pr.number, 1);
        fetch_threads(&api, "octocat", "Hello-World", 1)
            .await
            .unwrap();
        let d = fetch_details(&api, "octocat", "Hello-World", 1, &viewer)
            .await
            .unwrap();
        assert!(d.opened_at.is_some());
        assert_ne!(api.get::<Login>("/user", &[]).await.unwrap().login.len(), 0);
    }
}
