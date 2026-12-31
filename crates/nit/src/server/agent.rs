//! The page's requests about the agent: `/api/agent*`, `/api/guide`, `/api/coreview`,
//! `/api/learn`, `/api/ask`, `/api/auth*`, `/api/agents`, and an agent's own tools under `/mcp/*`.
//! The work behind them is `nit-ai`; here is what it reads from this review ([`Engine`]) and how
//! the page hears a refusal.

use std::sync::Arc;

use async_trait::async_trait;

use axum::body::Body;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::server::{coreview_key, fail, guide_key, internal, ok, ApiResult, AppState};
use nit_ai::coreview::account::{test_gaps, Tested};
use nit_ai::coreview::prompt::{review_block, Asked};
use nit_ai::coreview::{part_prompts, parts};
use nit_ai::guidelines::{guidelines_block, is_guideline_file, load_guidelines};
use nit_ai::history;
use nit_ai::jobs::ask::{ask_prompt, AskAt};
use nit_ai::jobs::guide::guide_prompt;
use nit_ai::jobs::{
    claude_status, codex_status, setup, Finish, JobRequest, NotStarted, Part, ReviewDone,
};
use nit_ai::place::{anchor, read_side, Spot};
use nit_ai::tools::{self, Engine, Question, Toolset};
use nit_app::conf::page::prefs_now;
use nit_app::sync::lock;
use nit_app::types::{CoReview, Draft, Lens, LiveEvent, Place, Side};
use nit_code::navigate::{FoundFile, Hits};
use nit_code::patch::{changed_paths, file_diff, hunk_ranges};
use nit_repo::git;

#[async_trait]
impl Engine for AppState {
    async fn intel(self: Arc<Self>, question: Question) -> Result<Value, String> {
        super::intel(&self, question).await
    }

    async fn patch(&self) -> Arc<String> {
        AppState::patch(self, false).await
    }

    async fn github(&self) -> Value {
        json!(&*self.github.current(false).await)
    }

    async fn introduced(&self) -> Value {
        super::intel::introduced(self).await
    }

    async fn security(self: Arc<Self>) -> Option<nit_app::types::SecurityScan> {
        super::security::settled(&self).await
    }

    fn scope(&self) -> (String, String) {
        (self.branch.clone(), self.base.clone())
    }

    async fn grep(&self, query: &str, regex: bool) -> Result<Hits, String> {
        self.nav
            .grep_for_agent(query, regex, is_guideline_file)
            .await
    }

    async fn multi_grep(
        &self,
        patterns: &[String],
        constraints: Option<&str>,
    ) -> Result<Hits, String> {
        self.nav
            .multi_grep_for_agent(patterns, constraints, is_guideline_file)
            .await
    }

    async fn find(&self, query: &str) -> Result<Vec<FoundFile>, String> {
        self.nav.find_for_agent(query, is_guideline_file).await
    }

    fn root(&self) -> &std::path::Path {
        &self.root
    }

    async fn comment(&self, comments: &[nit_ai::comments::Comment]) -> Result<String, String> {
        let patch = AppState::patch(self, false).await;
        let existing = self.store.drafts().map_err(|e| e.to_string())?;
        let placed =
            nit_ai::comments::place(comments, &patch, &existing, &self.root, &self.merge_base())
                .await;
        for draft in &placed.drafts {
            self.store.save_draft(draft).map_err(|e| e.to_string())?;
        }
        if !placed.drafts.is_empty() {
            self.publish(&LiveEvent::Drafts {
                drafts: placed.drafts.clone(),
            });
        }
        Ok(nit_ai::comments::answered(&placed))
    }

    async fn open_comments(&self, wait: bool) -> Result<String, String> {
        self.desk_comments(wait).await
    }

    async fn reply(&self, id: &str, body: &str) -> Result<String, String> {
        self.desk_reply(id, body).await
    }

    async fn reading(&self) -> Option<String> {
        super::context::reading(self).await
    }

    async fn recall(&self, key: &str) -> Option<Value> {
        super::context::recall(self, key)
    }

    async fn remember(&self, key: &str, answer: Value) {
        super::context::remember(self, key, &answer);
    }

    async fn executed(&self, run: &tools::execute::Executed) {
        super::context::executed(self, run);
    }
}

/// A pass or job that didn't start, as the page reads it. Locked is 402 with the reason's code
/// (`locked`) beside the message, so the page can show the Pro state rather than an error.
pub(super) fn not_started(e: NotStarted) -> ApiResult {
    match e {
        NotStarted::Locked(locked) => Err(fail(402, locked.to_string()).locked(json!(locked))),
        NotStarted::Other(e) => Err(fail(409, e)),
    }
}

/// The pass and the job under way, stopping them, and what a pass changed.
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/agent",
            get(
                |State(s): State<Arc<AppState>>| async move { ok(json!({"run": s.agent.state()})) },
            ),
        )
        .route(
            "/agent/job",
            get(|State(s): State<Arc<AppState>>| async move { ok(json!({"job": s.agent.job()})) }),
        )
        .route("/agent/stop", post(stop))
        .route("/agent/changes", get(changes))
}

/// What starts AI work: each needs an `Idempotency-Key`.
pub fn keyed_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/guide", post(guide))
        .route("/coreview", post(coreview))
        .route("/ask", post(ask))
}

/// Applying comments, undoing that, and learning from merged pull requests: what changes the
/// folder under review.
pub fn writing_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/agent/apply", post(apply))
        .route("/agent/undo", post(undo))
        .route("/learn", post(learn))
}

/// `/auth`, `/auth/codex` and `/agents`: what this machine has signed in and installed,
/// the same for every review, so nit's own Settings asks them too (`daemon/settings.rs`).
pub fn sign_in_routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/auth", get(|| async { ok(claude_status(None).await) }))
        .route("/agents", get(|| async { ok(agents()) }))
        .route(
            "/auth/codex",
            get(|| async { ok(codex_status(None).await) }),
        )
}

/// The other agents found on this machine, for Settings to offer by name: each one's id, name
/// and the command nit starts it with.
fn agents() -> Vec<KnownAgent> {
    let found = nit_agents::catalog::installed();
    found
        .iter()
        .map(|k| KnownAgent {
            id: k.id.clone(),
            name: k.name.clone(),
            command: k.command().join(" "),
        })
        .collect()
}

/// An agent that speaks ACP and is on this machine's PATH (`/api/agents`).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct KnownAgent {
    /// Its id in the ACP registry, and in config.toml (`ai.acp.agent`).
    id: String,
    name: String,
    /// What nit starts it with: `opencode acp`.
    command: String,
}

/// Where agents reach nit's tools: this review's address on the daemon.
fn base_url(s: &AppState) -> String {
    let page = crate::this_nit::review_path(&s.id);
    // Each run adds `/mcp/<token>` itself.
    format!(
        "{}{}",
        crate::this_nit::loopback(s.port),
        page.trim_end_matches('/')
    )
}

/// The open pull request's title and description, when there is one.
async fn open_pr(s: &AppState) -> (Option<String>, Option<String>) {
    let gh = s.github.current(false).await;
    gh.ready().map_or((None, None), |r| {
        (Some(r.pr.title.clone()), Some(r.body.clone()))
    })
}

/// The open pull request's threads, at their lines in this checkout, as nit last read them.
async fn posted_threads(s: &AppState) -> Vec<nit_repo::github::types::Thread> {
    let gh = s.github.current(false).await;
    gh.ready().map_or_default(|r| r.threads.clone())
}

pub(super) async fn apply(State(s): State<Arc<AppState>>, Json(body): Json<Value>) -> ApiResult {
    // Replies to GitHub threads are conversation, not code.
    let drafts: Vec<Draft> = s
        .drafts_to_send(body.get("ids"))
        .into_iter()
        .filter(|d| d.reply_to.is_none())
        .collect();
    if drafts.is_empty() {
        return Err(fail(400, "no comments to apply"));
    }
    let mut paths: Vec<String> = Vec::new();
    for d in &drafts {
        if !paths.contains(&d.path) {
            paths.push(d.path.clone());
        }
    }
    let guidelines = load_guidelines(&s.root, &s.base, &paths).await;
    let files = s.files(false).await;
    let patch = files.whole().await;
    // What the pass leaves is nit's own change, once it is over (`watch.rs`).
    *lock(&s.watched.pass_from) = Some(files.rev().to_owned());
    let tools = Toolset::Review {
        patch,
        guidelines: guidelines.clone(),
    };
    let setup = setup(None, Some(&s.repo_scope())).await;
    match s
        .agent
        .start(
            drafts,
            guidelines_block(&guidelines),
            Some((base_url(&s), tools)),
            setup,
        )
        .await
    {
        Ok(run) => ok(json!({"run": run})),
        Err(e) => {
            *lock(&s.watched.pass_from) = None;
            not_started(e)
        }
    }
}

pub(super) async fn stop(State(s): State<Arc<AppState>>) -> ApiResult {
    s.agent.stop();
    ok(json!({"ok": true}))
}

pub(super) async fn undo(State(s): State<Arc<AppState>>) -> ApiResult {
    s.own_write(s.agent.undo())
        .await
        .map_err(|e| fail(409, e))
        .and_then(ok)
}

pub(super) async fn changes(State(s): State<Arc<AppState>>) -> ApiResult {
    let patch = s.agent.changes().await.map_err(internal)?;
    Ok(([(header::CONTENT_TYPE, "text/plain")], patch).into_response())
}

async fn launch(s: &AppState, request: JobRequest) -> ApiResult {
    let setup = setup(Some(request.finish.kind()), Some(&s.repo_scope())).await;
    match s.agent.run_job(request, setup) {
        Ok(job) => ok(json!({"job": job})),
        Err(e) => not_started(e),
    }
}

/// The agent reads the review threads of the repository's recently merged pull requests whose
/// lines changed after them, and adds the problems raised in more than one to REVIEW.md, where
/// the change waits in the diff to be kept or not. `before` (`YYYY-MM-DD`) reads only pull
/// requests merged earlier: for measuring it on ones it hasn't read.
pub(super) async fn learn(State(s): State<Arc<AppState>>, Json(body): Json<Value>) -> ApiResult {
    let before = body.get("before").and_then(Value::as_str);
    if before.is_some_and(|day| !is_day(day)) {
        return Err(fail(400, "before is a day: YYYY-MM-DD"));
    }
    // Said before reading GitHub, which takes a while.
    if let Err(e) = s.agent.startable() {
        return not_started(e);
    }
    let merged =
        match nit_repo::github::read::merged_threads(&s.root, history::PULL_REQUESTS, before).await
        {
            Ok(merged) => merged,
            Err(nit_repo::github::NoConnection::SignedOut(e)) => {
                return Err(fail(409, e).signed_out());
            }
            Err(e) => return Err(fail(409, e.to_string())),
        };
    let path = s.root.join("REVIEW.md");
    let now = history::read(&path).await.map_err(|e| fail(409, e))?;
    let (prompt, threads) = history::prompt(&merged, &now);
    if threads == 0 {
        return Err(fail(
            409,
            format!(
                "None of the last {} merged pull requests has a review comment its author changed the lines of.",
                merged.len()
            ),
        ));
    }
    let request = JobRequest {
        parts: Part::whole(prompt),
        guidelines: None,
        tools: None,
        resume: None,
        finish: Finish::Learn {
            path,
            links: merged.into_iter().map(|m| (m.number, m.url)).collect(),
        },
    };
    launch(&s, request).await
}

/// `YYYY-MM-DD`, and nothing more to reach GitHub's search with it.
fn is_day(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// The agent arranges the files into chapters to read in order.
pub(super) async fn guide(State(s): State<Arc<AppState>>) -> ApiResult {
    let patch = s.patch(false).await;
    if patch.trim().is_empty() {
        return Err(fail(400, "nothing to review"));
    }
    let (title, body) = open_pr(&s).await;
    let request = JobRequest {
        parts: Part::whole(guide_prompt(&patch, title.as_deref(), body.as_deref())),
        guidelines: None,
        tools: Some((
            base_url(&s),
            Toolset::Guide {
                patch: Arc::clone(&patch),
            },
        )),
        resume: None,
        finish: Finish::Guide {
            patch,
            key: guide_key(&s),
        },
    };
    launch(&s, request).await
}

/// The most changed declarations whose tests are looked for: each is one search of the repo.
const MOST_TESTED: usize = 20;

/// The declarations in code (not tests, generated files or docs) the change alters, with the
/// test files that use them, in the change and outside it: by nit's own reading of the code
/// (the blast radius, then each name's uses) and its file categories.
pub(super) async fn tested(
    s: &AppState,
    diff: &str,
    categories: &std::collections::BTreeMap<String, nit_app::types::FileCategory>,
) -> Vec<Tested> {
    use nit_app::types::FileCategory;
    let impact = s.nav.impact(diff).await;
    // Read out before the searches: what the loop holds across them must be its own.
    let declared: Vec<(String, String, u32)> = impact["symbols"]
        .as_array()
        .into_iter()
        .chain(impact["quiet"].as_array())
        .flatten()
        .filter(|d| d["removed"] != true)
        .filter_map(|d| {
            let file = d["path"]
                .as_str()
                .filter(|p| !categories.contains_key(*p))?;
            let line = d["line"].as_u64().and_then(|l| u32::try_from(l).ok());
            Some((
                file.to_owned(),
                d["name"].as_str()?.to_owned(),
                line.unwrap_or(0),
            ))
        })
        .take(MOST_TESTED)
        .collect();
    let is_test = |file: &str| {
        categories
            .get(file)
            .copied()
            .or_else(|| nit_repo::categories::category_by_path(file))
            == Some(FileCategory::Test)
    };
    let names: Vec<&str> = declared.iter().map(|(_, name, _)| name.as_str()).collect();
    let found = s.nav.references_each(&names, diff).await;
    let mut out = Vec::new();
    for ((file, name, line), uses) in declared.into_iter().zip(found) {
        let (mut in_change, mut elsewhere): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        for place in uses.changed.iter().chain(&uses.untouched) {
            if !is_test(&place.path) {
                continue;
            }
            let list = if place.in_diff {
                &mut in_change
            } else {
                &mut elsewhere
            };
            if !list.contains(&place.path) {
                list.push(place.path.clone());
            }
        }
        out.push(Tested {
            path: file,
            name,
            line,
            in_change,
            elsewhere,
        });
    }
    out
}

/// What changed since the last co-review, when this review was co-reviewed before at a commit
/// the branch still has and has moved on from: that commit and the diff from it. A rewritten
/// history (a force-push) or no commit since gives `None`: the whole change is reviewed.
async fn since_last(s: &AppState, head: &str) -> Option<(String, Arc<String>)> {
    let last: CoReview = serde_json::from_value(s.store.setting(&coreview_key(s))).ok()?;
    let then = last.head;
    if then.is_empty() || then == head {
        return None;
    }
    if !git::is_ancestor(&s.root, &then, "HEAD").await {
        return None;
    }
    let patch = nit_repo::assemble::diff(&s.root, &then, false).await;
    (!patch.trim().is_empty()).then(|| (then, Arc::new(patch)))
}

/// What review answers an agent first, for this change: nit's own findings, what it can break
/// and its CI. The whole change it ends with when small is in the co-review's diff already.
async fn found(s: &Arc<AppState>) -> String {
    let engine: Arc<dyn Engine> = Arc::clone(s) as Arc<dyn Engine>;
    review_block(&tools::first_turn::brief(&engine).await.found)
}

/// What the security scanners found in the change, which `found` waited for: the agent decides
/// whether each matters.
fn security_found(s: &AppState) -> Vec<nit_app::types::SecurityFinding> {
    s.security.now().map_or_default(|scan| scan.findings)
}

/// The drafts proposed by a co-review that are still waiting on the reviewer.
fn proposals_waiting(s: &AppState) -> Vec<Draft> {
    s.store
        .drafts()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.proposal.is_some())
        .collect()
}

/// The agent reviews the diff; what survives nit's checks becomes proposed drafts. `{lens}`
/// names a focus ([`Lens`]); none is general, and one nit doesn't know is refused. Reviewed before
/// at a commit the branch has moved on from, only what changed since is reviewed, and the
/// earlier proposals it resolved are taken off, unless `{scope: "all"}` asks for all of it.
pub(super) async fn coreview(
    State(s): State<Arc<AppState>>,
    body: Option<Json<Value>>,
) -> ApiResult {
    let body = body.map_or_default(|Json(b)| b);
    let lens: Lens = match body.get("lens") {
        None | Some(Value::Null) => Lens::default(),
        Some(lens) => {
            serde_json::from_value(lens.clone()).map_err(|e| fail(400, format!("lens: {e}")))?
        }
    };
    let patch = s.patch(false).await;
    if patch.trim().is_empty() {
        return Err(fail(400, "nothing to review"));
    }
    let paths = changed_paths(&patch);
    let guidelines = load_guidelines(&s.root, &s.base, &paths).await;
    let categories = super::review::categorized(&s.root, &paths).await;
    let (title, description) = open_pr(&s).await;
    // What reviewers already said on the pull request: the agent is told, and a finding on one
    // of their lines is left out.
    let posted = posted_threads(&s).await;
    let nits = prefs_now().nits;
    let gaps = test_gaps(&tested(&s, &patch, &categories).await);
    // What this reviewer kept dismissing here, for the agent to raise fewer of or check harder.
    let dismissed = super::learned::learned_now(&s).map_or_default(|l| l.prompt);
    let head = git::head(&s.root).await;
    let since = if body["scope"] == "all" {
        None
    } else {
        since_last(&s, &head).await
    };
    // The last co-review's proposals still waiting: the new one says which the commits fixed.
    let earlier = if since.is_some() {
        proposals_waiting(&s)
    } else {
        Vec::new()
    };
    // A hunk that only reflows code or adds a trailing comma can't hide a bug: the agent isn't
    // sent it, and can still read it with file_diff. Reordered imports stay: order can matter.
    let reformatted = (s.nav)
        .noise_hunks(
            &patch,
            &[
                nit_code::tokendiff::Noise::Layout,
                nit_code::tokendiff::Noise::Commas,
            ],
        )
        .await;
    let sent = match &since {
        // Its old side is the last co-review's commit, which the noise was not read against.
        Some((_, new)) => Arc::clone(new),
        None if reformatted.is_empty() => Arc::clone(&patch),
        None => Arc::new(nit_code::tokendiff::without_hunks(&patch, &reformatted)),
    };
    let found = found(&s).await;
    // A change too large for one prompt is reviewed in parts, each with its part's diff whole,
    // and each part by one reviewer per angle.
    let parts = parts(&sent, &categories);
    let reformatted_in = |files: &[String]| -> usize {
        if since.is_some() {
            return 0;
        }
        files
            .iter()
            .filter_map(|f| reformatted.get(f))
            .map(std::collections::BTreeSet::len)
            .sum()
    };
    let asked = Asked {
        title: title.as_deref(),
        description: description.as_deref(),
        lens,
        nits,
        since: since.as_ref().map(|(commit, _)| commit.as_str()),
        earlier: &earlier,
        dismissed: &dismissed,
        posted: &posted,
    };
    let parts = part_prompts(&sent, &parts, &reformatted_in, &found, &asked, &guidelines)
        .into_iter()
        .map(|(files, prompt)| Part { prompt, files })
        .collect();
    let request = JobRequest {
        parts,
        guidelines: Some(guidelines.clone()),
        tools: Some((
            base_url(&s),
            Toolset::Review {
                patch: Arc::clone(&patch),
                guidelines: guidelines.clone(),
            },
        )),
        resume: None,
        finish: Finish::Review(Box::new(ReviewDone {
            guidelines,
            nits,
            merge_base: s.merge_base().to_string(),
            key: coreview_key(&s),
            categories,
            lens,
            head,
            since: since.map(|(commit, _)| commit),
            earlier,
            gaps,
            security: security_found(&s),
            posted,
        })),
    };
    launch(&s, request).await
}

/// What `/api/ask` is sent: a question about lines `start..=end` of one side of `path`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AskBody {
    path: String,
    side: Side,
    start: u32,
    end: u32,
    question: String,
    /// The last answer's session, to continue it.
    #[serde(default)]
    follow_up: Option<String>,
}

/// A question about lines, answered in place; `followUp` continues the last answer's session.
pub(super) async fn ask(State(s): State<Arc<AppState>>, Json(b): Json<AskBody>) -> ApiResult {
    let AskBody {
        path,
        side,
        start,
        end,
        question,
        follow_up,
    } = b;
    let asked = !question.trim().is_empty() && question.encode_utf16().count() <= 4000;
    if !asked || !s.valid_path(&path) || start < 1 || end < start {
        return Err(fail(400, "invalid question"));
    }
    let path = path.as_str();
    let whole = s.patch(false).await;
    let diff = file_diff(&whole, path);
    let files = hunk_ranges(&diff);
    let read = Spot::on(&files, side, path).map_or(path, |spot| spot.read);
    let Some(text) = read_side(&s.root, &s.merge_base(), side, read.to_owned()).await else {
        return Err(fail(404, "file not found"));
    };
    let guidelines = load_guidelines(&s.root, &s.base, &[path.to_owned()]).await;
    let at = Place {
        path: path.to_owned(),
        side,
        start,
        end,
    };
    let selected = anchor(&text, start, end);
    let prompt = ask_prompt(&AskAt {
        question: &question,
        path,
        side,
        start,
        end,
        lines: &selected,
        file_diff: &diff,
        guidelines: &guidelines,
    });
    let follow_up = follow_up.filter(|id| {
        (8..=64).contains(&id.len())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    let request = JobRequest {
        parts: Part::whole(prompt),
        guidelines: Some(guidelines.clone()),
        tools: Some((
            base_url(&s),
            Toolset::Review {
                patch: whole,
                guidelines,
            },
        )),
        resume: follow_up,
        finish: Finish::Ask {
            at,
            anchor: selected,
            question,
        },
    };
    launch(&s, request).await
}

/// nit's tools for an agent's run: the token in the path is the run's. Those of `nit mcp` are
/// part of nit Pro: on Community every call is answered with why, for the agent to pass on.
pub(crate) async fn mcp(
    State(s): State<Arc<AppState>>,
    UrlPath(token): UrlPath<String>,
    req: Request<Body>,
) -> axum::response::Response {
    let tools = s.agent.runs().clone();
    let locked = s.agent.tools_locked(&token).map(|why| {
        format!(
            "nit mcp is part of nit Pro, and this nit is Community, so nit's tools answer \
             nothing here. Tell the person this: {why} nit license shows where things stand."
        )
    });
    tools::serve::serve(&tools, &token, s, crate::this_nit::VERSION, locked, req).await
}

#[cfg(test)]
mod tests {
    use nit_app::license::Locked;

    use super::*;

    #[tokio::test]
    async fn a_locked_job_is_a_402_problem_with_the_reasons_code() {
        let Err(refused) = not_started(NotStarted::Locked(Locked::NoKey)) else {
            panic!("a locked job is refused")
        };
        let response = refused.into_response();
        assert_eq!(response.status(), axum::http::StatusCode::PAYMENT_REQUIRED);
        let body = axum::body::to_bytes(response.into_body(), 10_000)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "locked");
        assert_eq!(body["locked"]["locked"], "no-key");
        assert!(not_started(NotStarted::Other("busy".into())).is_err());
    }

    #[test]
    fn a_known_agent_is_its_id_name_and_command() {
        let agent = KnownAgent {
            id: "opencode".into(),
            name: "OpenCode".into(),
            command: "opencode acp".into(),
        };
        assert_eq!(
            json!(agent),
            json!({"id": "opencode", "name": "OpenCode", "command": "opencode acp"})
        );
    }
}
