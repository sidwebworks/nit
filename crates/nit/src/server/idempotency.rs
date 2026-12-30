//! `Idempotency-Key` on the routes that start work or post somewhere (`plans/http-api-v1.md`). A
//! request whose answer was lost is sent again with the same key: the kept answer comes back,
//! and the work isn't done twice.

use std::sync::Arc;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use super::api::{fail, internal, ApiError, Problem, PROBLEM_JSON};
use super::state::AppState;
use nit_app::store::{Claim, Kept, Store};
use nit_app::types::now_ms;

/// The header the page sends.
pub const KEY: &str = "idempotency-key";

/// Set on an answer that was kept from the first time the key was used.
pub const REPLAYED: &str = "idempotent-replayed";

/// The largest body hashed for a key. Every keyed route takes a small JSON body.
const MOST_BODY: usize = 8 * 1024 * 1024;

/// Where answers are kept, and what keeps one route's keys apart from another's.
pub trait Ledger: Clone + Send + Sync + 'static {
    fn store(&self) -> &Store;
    /// The review, or nit itself.
    fn scope(&self) -> String;
}

impl Ledger for Arc<AppState> {
    fn store(&self) -> &Store {
        &self.store
    }
    fn scope(&self) -> String {
        format!("review:{}", self.id)
    }
}

/// A key as the draft standard has it: 1 to 255 visible characters.
fn valid_key(key: &str) -> bool {
    (1..=255).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

/// The answer to a keyed request: the kept one when its key was used before, else the route's,
/// kept for the key unless it says the same request may succeed later.
pub async fn guard<L: Ledger>(State(ledger): State<L>, req: Request, next: Next) -> Response {
    let key = req
        .headers()
        .get(KEY)
        .and_then(|v| v.to_str().ok())
        .filter(|k| valid_key(k))
        .map(str::to_owned);
    let Some(key) = key else {
        return fail(400, "This request needs an Idempotency-Key header.")
            .code("idempotency_key_required")
            .into_response();
    };
    let scope = format!("{} {} {}", ledger.scope(), req.method(), req.uri().path());
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MOST_BODY).await else {
        return fail(413, "That request is too large.").into_response();
    };
    let hash = nit_app::id::hex(&Sha256::digest(&bytes));
    let now = now_ms();
    let _ = ledger.store().reap_kept(now);
    match ledger.store().claim_key(&scope, &key, &hash, now) {
        Err(e) => return internal(e).into_response(),
        Ok(Claim::Running) => {
            return fail(409, "A request with this Idempotency-Key is still running.")
                .code("idempotency_in_progress")
                .transient(true)
                .retry_after(1)
                .into_response()
        }
        Ok(Claim::Reused) => {
            return fail(422, "This Idempotency-Key was used for another request.")
                .code("idempotency_key_reused")
                .into_response()
        }
        Ok(Claim::Done(kept)) => return replay(kept),
        Ok(Claim::New) => {}
    }
    let req = Request::from_parts(parts, Body::from(bytes));
    // Run to the end whatever becomes of the page that asked: dropped where it stands, the work
    // would stop half done and its key would say it is running until nit restarts.
    let settled = tokio::spawn(async move {
        let response = next.run(req).await;
        settle(&ledger, &scope, &key, response).await
    });
    settled
        .await
        .unwrap_or_else(|e| internal(format!("a keyed request stopped: {e}")).into_response())
}

/// Keeps `response` for the key, or lets the key go when it says to try again.
async fn settle<L: Ledger>(ledger: &L, scope: &str, key: &str, response: Response) -> Response {
    let (parts, body) = response.into_parts();
    let bytes = match to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = ledger.store().release_key(scope, key);
            return internal(format!("a keyed answer couldn't be read: {e}")).into_response();
        }
    };
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let kept = if transient(parts.status, &content_type, &bytes) {
        ledger.store().release_key(scope, key)
    } else {
        ledger.store().keep_answer(
            scope,
            key,
            &Kept {
                status: parts.status.as_u16(),
                content_type,
                body: bytes.to_vec(),
            },
        )
    };
    if let Err(e) = kept {
        nit_app::term::error(&anyhow::anyhow!(
            "an Idempotency-Key's answer wasn't kept: {e}"
        ));
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// Whether an answer says the same request may succeed later: a problem says so itself.
fn transient(status: StatusCode, content_type: &str, body: &Bytes) -> bool {
    if content_type.starts_with(PROBLEM_JSON) {
        if let Ok(problem) = serde_json::from_slice::<Problem>(body) {
            return problem.is_transient;
        }
    }
    matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504)
}

fn replay(kept: Kept) -> Response {
    let status = StatusCode::from_u16(kept.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (status, kept.body).into_response();
    let headers = response.headers_mut();
    if let Ok(kind) = HeaderValue::from_str(&kept.content_type) {
        headers.insert(header::CONTENT_TYPE, kind);
    }
    headers.insert(REPLAYED, HeaderValue::from_static("true"));
    response
}

/// What a key still running when nit stopped answers from now on: nobody knows how far its work
/// got, so it is not run again. A new key runs it again, once you have checked.
#[must_use]
pub fn outcome_unknown() -> Kept {
    let problem = ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "nit stopped while this request ran: it may or may not have been done. Check, then try again.",
    )
    .code("outcome_unknown")
    .problem();
    Kept {
        status: 500,
        content_type: PROBLEM_JSON.to_owned(),
        body: serde_json::to_vec(&problem).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use axum::Router;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    #[derive(Clone)]
    struct Test(Arc<(tempfile::TempDir, Store, AtomicUsize)>);

    impl Ledger for Test {
        fn store(&self) -> &Store {
            &self.0 .1
        }
        fn scope(&self) -> String {
            "test".into()
        }
    }

    fn app() -> (Router, Test) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(&dir.path().join("nit.db"), "").unwrap();
        let test = Test(Arc::new((dir, store, AtomicUsize::new(0))));
        let ran = test.clone();
        let router = Router::new()
            .route(
                "/work",
                post(move || {
                    let ran = ran.clone();
                    async move {
                        let n = ran.0 .2.fetch_add(1, Ordering::SeqCst) + 1;
                        axum::Json(serde_json::json!({ "n": n })).into_response()
                    }
                }),
            )
            .route(
                "/busy",
                post(|| async { fail(503, "busy").into_response() }),
            )
            .route("/no", post(|| async { fail(400, "no").into_response() }))
            .route_layer(axum::middleware::from_fn_with_state(
                test.clone(),
                guard::<Test>,
            ));
        (router, test)
    }

    async fn post_with(app: &Router, path: &str, key: Option<&str>, body: &str) -> Response {
        let mut req = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        if let Some(key) = key {
            req = req.header(KEY, key);
        }
        app.clone()
            .oneshot(req.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap()
    }

    async fn json_of(response: Response) -> serde_json::Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn the_same_key_answers_what_it_did_and_does_the_work_once() {
        let (app, test) = app();
        let first = post_with(&app, "/work", Some("k1"), "{}").await;
        assert_eq!(first.status(), 200);
        assert!(first.headers().get(REPLAYED).is_none());
        assert_eq!(json_of(first).await["n"], 1);
        let again = post_with(&app, "/work", Some("k1"), "{}").await;
        assert_eq!(again.headers()[REPLAYED], "true");
        assert_eq!(json_of(again).await["n"], 1);
        assert_eq!(test.0 .2.load(Ordering::SeqCst), 1);
        assert_eq!(
            json_of(post_with(&app, "/work", Some("k2"), "{}").await).await["n"],
            2
        );
    }

    #[tokio::test]
    async fn a_key_is_needed_and_is_for_one_request() {
        let (app, _) = app();
        let none = post_with(&app, "/work", None, "{}").await;
        assert_eq!(none.status(), 400);
        assert_eq!(json_of(none).await["code"], "idempotency_key_required");
        post_with(&app, "/work", Some("k"), r#"{"a":1}"#).await;
        let other = post_with(&app, "/work", Some("k"), r#"{"a":2}"#).await;
        assert_eq!(other.status(), 422);
        assert_eq!(json_of(other).await["code"], "idempotency_key_reused");
    }

    #[tokio::test]
    async fn a_transient_failure_is_not_kept_and_a_refusal_is() {
        let (app, test) = app();
        assert_eq!(
            post_with(&app, "/busy", Some("k"), "{}").await.status(),
            503
        );
        // Let go: the same key asks again.
        assert_eq!(
            test.store()
                .claim_key(
                    "test POST /busy",
                    "k",
                    &nit_app::id::hex(&Sha256::digest(b"{}")),
                    0
                )
                .unwrap(),
            Claim::New
        );
        assert_eq!(post_with(&app, "/no", Some("k"), "{}").await.status(), 400);
        let again = post_with(&app, "/no", Some("k"), "{}").await;
        assert_eq!(again.status(), 400);
        assert_eq!(again.headers()[REPLAYED], "true");
    }

    #[tokio::test]
    async fn a_key_running_when_nit_stopped_says_the_outcome_is_unknown() {
        let (app, test) = app();
        let hash = nit_app::id::hex(&Sha256::digest(b"{}"));
        test.store()
            .claim_key("test POST /work", "k", &hash, now_ms())
            .unwrap();
        let running = post_with(&app, "/work", Some("k"), "{}").await;
        assert_eq!(running.status(), 409);
        assert_eq!(running.headers()[header::RETRY_AFTER], "1");
        assert_eq!(json_of(running).await["isTransient"], true);
        test.store().interrupt_keys(&outcome_unknown()).unwrap();
        let unknown = post_with(&app, "/work", Some("k"), "{}").await;
        assert_eq!(unknown.status(), 500);
        assert_eq!(json_of(unknown).await["code"], "outcome_unknown");
        assert_eq!(test.0 .2.load(Ordering::SeqCst), 0);
    }
}
