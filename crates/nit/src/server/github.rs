//! The pull request on GitHub: its state, sending the review, resolving a thread.

use axum::extract::{Path as UrlPath, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{fail, ok, valid_node_id, ApiResult, Fresh};
use super::state::Shared;
use nit_app::term;
use nit_repo::github::types::ReviewEvent;

pub(super) async fn github_state(State(s): State<Shared>, Query(fresh): Query<Fresh>) -> ApiResult {
    ok(&*s.github.current(fresh.asked()).await)
}

#[derive(Deserialize)]
pub(super) struct ReviewBody {
    event: Option<String>,
    summary: Option<Value>,
    ids: Option<Value>,
    /// One comment posted at once rather than with a review.
    #[serde(default)]
    single: bool,
}

/// `POST /github/reviews`, with an `Idempotency-Key`: the same request asked again answers what
/// the first did. It runs to the end whatever becomes of the page that asked
/// (`idempotency::guard`).
pub(super) async fn github_review(
    State(s): State<Shared>,
    Json(body): Json<ReviewBody>,
) -> ApiResult {
    // Read here, not by the body's type: an unknown event is a 400, as a missing one is.
    let event = body
        .event
        .and_then(|e| serde_json::from_value::<ReviewEvent>(Value::String(e)).ok());
    let Some(event) = event else {
        return Err(fail(400, "invalid review"));
    };
    let drafts = s.drafts_to_send(body.ids.as_ref());
    // A single comment is one draft and no verdict.
    if body.single && (drafts.len() != 1 || event != ReviewEvent::Comment) {
        return Err(fail(
            400,
            "a single comment is one comment, with no verdict",
        ));
    }
    let drafts = s.on_pull_request(drafts).await;
    let summary = body
        .summary
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Each draft goes as soon as GitHub took its comment, whatever becomes of the others: a post
    // that stops part way (nit stopped, GitHub failed) leaves no posted comment still a draft, to
    // be posted a second time by the same request asked again.
    let posted = |id: &str| {
        if let Err(e) = s.store.delete_draft(id) {
            term::error(&anyhow::anyhow!(
                "a comment was posted but its draft couldn't be removed: {e}"
            ));
        }
    };
    match s
        .github
        .post_review(&drafts, event, summary, body.single, &posted)
        .await
    {
        Ok(result) => {
            let n = result.posted.len();
            let comments = if n == 1 { "comment" } else { "comments" };
            // Kept back, still drafts: their lines couldn't be checked against the pull request.
            if let Some(first) = result.unchecked.first() {
                let k = result.unchecked.len();
                let held = if k == 1 { "comment" } else { "comments" };
                term::log(
                    &format!(
                        "{} {k} {held} on lines not sent, still drafts: {}",
                        term::color::yellow("!"),
                        first.error
                    ),
                    &[],
                );
            }
            let line = match result.submit_error.as_deref() {
                // The comments are in the pending review on GitHub; the verdict was refused.
                Some(why) => format!(
                    "{} GitHub took {n} {comments} into a pending review and didn't publish it: {why}",
                    term::color::yellow("!")
                ),
                None => format!(
                    "{} posted to GitHub: {n} {comments}",
                    term::color::green("✓")
                ),
            };
            term::log(&line, &[]);
            ok(result)
        }
        Err(e) => {
            term::log(
                &format!(
                    "{} GitHub didn't take the review: {e}",
                    term::color::red("✕")
                ),
                &[],
            );
            Err(fail(502, e))
        }
    }
}

/// `PUT /github/threads/{id}/resolved`: the thread resolved or not, as the body says.
pub(super) async fn github_resolve(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Value>,
) -> ApiResult {
    let Some(resolved) = body["resolved"].as_bool().filter(|_| valid_node_id(&id)) else {
        return Err(fail(400, "invalid request"));
    };
    let host = nit_repo::git::origin(&s.root)
        .await
        .map_or_else(|| "github.com".to_string(), |remote| remote.host);
    let context = std::sync::Arc::new(super::plugins::review_context(&s).await);
    let input = nit_plugins::forge::ResolveThreadInput {
        thread_id: id.clone(),
        resolved,
    };
    match s
        .plugins
        .forge::<nit_plugins::forge::ResolveThread>(&host, &input, context)
        .await
    {
        Ok(_) => ok(json!({"ok": true})),
        Err(e) if super::plugins::use_own(&e) => {
            s.github
                .set_resolved(&id, resolved)
                .await
                .map_err(|e| fail(502, e))?;
            ok(json!({"ok": true}))
        }
        Err(e) => Err(super::plugins::forge_refusal(&e)),
    }
}
