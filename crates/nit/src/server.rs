//! One review's routes, served by
//! the daemon under `/r/<id>/` (`daemon.rs` checks the host, origin and sign-in first).
//!
//! Each file here is one part of the page: `state` is what every request about a review reads,
//! `api` is how a handler answers, and the rest are the handlers, by what the page asks about.

pub mod agent;
mod api;
mod code;
mod conflicts;
mod context;
mod desk;
mod drafts;
pub mod event_log;
mod github;
pub(crate) mod idempotency;
pub mod intel;
pub(crate) mod languages;
mod learned;
pub mod marks;
pub mod ops;
mod page;
pub mod people;
mod plugins;
mod rating;
mod review;
mod search;
pub(crate) mod security;
pub mod servers;
pub mod settings;
mod shape;
mod sides;
mod state;
#[cfg(test)]
pub(crate) mod typescript;
pub mod watch;

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::Router;

pub use api::{fail, internal, ok, ApiError, ApiResult, Fresh, Problem};
pub use code::intel;
pub use page::{asset, boot_script, editor_theme, index, panel};
pub use rating::{kept as kept_rating, rated};
pub use review::{coreview_key, guide_key, read_again};
pub use settings::watch_settings;
pub use shape::{kept as kept_shape, Progress};
pub use state::{AppState, Opened, Parts, Shared};

/// How long an answer takes before the log says so.
const SLOW: Duration = Duration::from_secs(10);

/// Waits for the answer to a question (`path`, without what it asks about), and says in the log
/// when it is slow: once while it is still being worked out, as it may never end, and once it is.
pub async fn timed<T>(path: &str, answer: impl Future<Output = T>) -> T {
    let started = Instant::now();
    let mut answer = std::pin::pin!(answer);
    if let Ok(quick) = tokio::time::timeout(SLOW, &mut answer).await {
        return quick;
    }
    let log = |what: String| nit_app::term::log(&format!("Slow: {path} {what}"), &[]);
    log(format!("has no answer after {} s", SLOW.as_secs()));
    let answer = answer.await;
    log(format!("answered after {} s", started.elapsed().as_secs()));
    answer
}

pub fn router(state: Shared) -> Router {
    let root = state.root.clone();
    routes(state, move || nit_repo::copies::holds(&root))
}

/// [`router`], where `is_copy` says whether the review is in nit's copy of a repository.
///
/// The review's API is at `/api/…` here: the daemon hands it `/api/v1/reviews/<id>/…` with that
/// prefix put in its place (`daemon/routes.rs`). Anything else is the page, at `/r/<id>/…`.
fn routes<F>(state: Shared, is_copy: F) -> Router
where
    F: Fn() -> bool + Clone + Send + Sync + 'static,
{
    Router::new()
        .nest("/api", api(&state, is_copy))
        .route("/mcp/{token}", axum::routing::any(agent::mcp))
        .fallback(get(page::page))
        .with_state(state)
}

/// The review's resources (`plans/http-api-v1.md`). What the page asks while it reads the review
/// is not here: it goes over `/api/v1/events` ([`ops`]).
fn api<F>(state: &Shared, is_copy: F) -> Router<Shared>
where
    F: Fn() -> bool + Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/desk", get(desk::state))
        .route("/image", get(sides::image))
        .route("/image-diff", get(sides::image_diff))
        .route(
            "/drafts/{id}",
            put(drafts::save_draft).delete(drafts::delete_draft),
        )
        .route("/drafts/{id}/changes", get(desk::changes))
        .route("/intel/status", get(intel::intel_status))
        .route("/intel/servers/{id}/enabled", put(intel::intel_switch))
        .route("/intel/servers/{id}/install", post(intel::intel_install))
        .route("/github", get(github::github_state))
        .route("/github/threads/{id}/resolved", put(github::github_resolve))
        .route("/learned", get(learned::learned).delete(learned::forget))
        .route("/learned/dismissals", delete(learned::forget_dismissals))
        .route("/context", get(context::context))
        .route("/context/{what}", delete(context::forget))
        .route("/asks", get(drafts::asks))
        .route("/asks/{id}", delete(drafts::delete_ask))
        .route("/open-in-editor", post(settings::open_in_editor))
        .route("/reveal", post(settings::reveal))
        .route("/viewed", put(review::set_viewed))
        .route("/settings/repo", get(settings::repo_now))
        .merge(settings::routes())
        .merge(languages::routes())
        .merge(agent::routes())
        .merge(conflicts::routes())
        .merge(plugins::routes())
        .merge(security::routes())
        .merge(keyed(state, keyed_routes()))
        .merge(read_only_where(keyed(state, writing()), is_copy))
        .fallback(|| async { fail(404, "nit has no such API route").into_response() })
}

/// What starts work or posts somewhere: each needs an `Idempotency-Key`, so an answer lost on
/// the way can be asked for again without doing the work twice ([`idempotency`]).
fn keyed_routes() -> Router<Shared> {
    Router::new()
        .route("/drafts/{id}/replies", post(desk::reply))
        .route("/github/reviews", post(github::github_review))
        .merge(agent::keyed_routes())
        .merge(plugins::keyed_routes())
        .merge(security::keyed_routes())
}

fn keyed(state: &Shared, routes: Router<Shared>) -> Router<Shared> {
    routes.route_layer(middleware::from_fn_with_state(
        Arc::clone(state),
        idempotency::guard::<Shared>,
    ))
}

/// What changes the folder under review: its files, its git state or its packages. A route that
/// writes goes here, so a review in nit's copy of a repository refuses it ([`read_only_where`]),
/// before its key is looked at.
fn writing() -> Router<Shared> {
    Router::new()
        .route("/drafts/{id}/apply", post(drafts::apply_suggestion))
        .route("/reverts", post(drafts::revert_change))
        .route("/packages/install", post(intel::install_packages))
        .merge(agent::writing_routes())
        .merge(conflicts::writing_routes())
}

/// A review in nit's copy of a repository (`nit_repo::copies`) is for reading: `routes` are
/// refused where `is_copy`, as the copy is moved to the next commit a link names.
fn read_only_where<S, F>(routes: Router<S>, is_copy: F) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    F: Fn() -> bool + Clone + Send + Sync + 'static,
{
    routes.route_layer(middleware::from_fn(move |req: Request, next: Next| {
        let is_copy = is_copy.clone();
        async move {
            if is_copy() {
                return fail(
                    403,
                    "This is nit's copy of the repository, for reading: nothing is written in it. Clone the repository to change it.",
                )
                .code("read_only_copy")
                .into_response();
            }
            next.run(req).await
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::header;
    use nit_repo::git;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    /// A repository with `a.txt`, and `out`: a link to a folder beside it, outside it.
    async fn repository(dir: &std::path::Path) -> std::path::PathBuf {
        let root = dir.join("repo");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret\n").unwrap();
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "t"],
            vec!["add", "."],
            vec!["commit", "-qm", "a"],
        ] {
            git::run(&root, args).await;
        }
        root
    }

    async fn answer(routes: &Router, request: Request) -> (u16, Value) {
        let response = routes.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn get(uri: &str) -> Request {
        Request::get(uri).body(Body::empty()).unwrap()
    }

    fn post(uri: &str) -> Request {
        Request::post(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap()
    }

    /// What request `op` answers for the review `s`: its output, or its problem's status.
    async fn ask(s: &Shared, op: &str, input: Value) -> Result<Value, u16> {
        let found = ops::REVIEW.get(op).unwrap_or_else(|| panic!("no {op}"));
        found
            .run(Arc::clone(s), input, Arc::new(nit_app::progress::unsaid))
            .await
            .map_err(|e| e.status.as_u16())
    }

    #[tokio::test]
    async fn a_file_is_read_only_from_inside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path()).await;
        let s = state::for_tests(&root, dir.path()).await;
        assert!(ask(&s, "file.read", json!({"path": "a.txt"})).await.is_ok());
        for prev in ["out/secret.txt", "../outside/secret.txt", "/etc/hosts"] {
            let asked = ask(&s, "file.read", json!({"path": "a.txt", "prev": prev})).await;
            assert_eq!(asked, Err(400), "prev={prev}");
        }
        let asked = ask(&s, "file.read", json!({"path": "out/secret.txt"})).await;
        assert_eq!(asked, Err(400));
    }

    #[tokio::test]
    async fn the_base_side_is_read_only_from_inside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path()).await;
        let s = state::for_tests(&root, dir.path()).await;
        let routes = router(Arc::clone(&s));
        assert!(ask(&s, "file.symbols", json!({"path": "a.txt"}))
            .await
            .is_ok());
        for prev in ["out/secret.txt", "../outside/secret.txt", "/etc/hosts"] {
            let asked = ask(&s, "file.symbols", json!({"path": "a.txt", "prev": prev})).await;
            assert_eq!(asked, Err(400), "symbols prev={prev}");
            let asked = get(&format!("/api/image-diff?path=a.png&prev={prev}.png"));
            assert_eq!(
                answer(&routes, asked).await.0,
                400,
                "image diff prev={prev}"
            );
        }
    }

    #[tokio::test]
    async fn a_copy_refuses_what_writes_and_only_that() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path()).await;
        let routes = routes(state::for_tests(&root, dir.path()).await, || true);
        // One of each kind of route that writes: refused before its key is looked at.
        for path in [
            "/api/drafts/x/apply",
            "/api/reverts",
            "/api/packages/install",
            "/api/agent/apply",
            "/api/conflicts/resolve",
        ] {
            let (status, problem) = answer(&routes, post(path)).await;
            assert_eq!(status, 403, "{path}");
            assert_eq!(problem["code"], "read_only_copy", "{path}");
        }
        assert_eq!(answer(&routes, get("/api/desk")).await.0, 200);
    }

    #[tokio::test]
    async fn what_starts_work_needs_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path()).await;
        let routes = router(state::for_tests(&root, dir.path()).await);
        for path in [
            "/api/drafts/x/apply",
            "/api/github/reviews",
            "/api/plugins/runs",
            "/api/security/scans",
            "/api/coreview",
        ] {
            let (status, problem) = answer(&routes, post(path)).await;
            assert_eq!(status, 400, "{path}");
            assert_eq!(problem["code"], "idempotency_key_required", "{path}");
        }
    }

    #[tokio::test]
    async fn the_api_answers_with_problems_and_the_page_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path()).await;
        let routes = router(state::for_tests(&root, dir.path()).await);
        // A route that moved to `/api/v1/events` is not here any more, and says so as JSON.
        let (status, problem) = answer(&routes, get("/api/file?path=a.txt")).await;
        assert_eq!((status, &problem["code"]), (404, &json!("not_found")));
        // Marking a file viewed says which patch the page read.
        let viewed = Request::put("/api/viewed")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"paths":["a.txt"],"viewed":true}"#))
            .unwrap();
        let (status, problem) = answer(&routes, viewed).await;
        assert_eq!(
            (status, &problem["code"]),
            (428, &json!("precondition_required"))
        );
        let viewed = Request::put("/api/viewed")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, "\"not-the-patch\"")
            .body(Body::from(r#"{"paths":["a.txt"],"viewed":true}"#))
            .unwrap();
        let (status, problem) = answer(&routes, viewed).await;
        assert_eq!((status, &problem["code"]), (412, &json!("review_changed")));
        // The page itself.
        let page = routes.clone().oneshot(get("/")).await.unwrap();
        assert_ne!(page.status(), 404);
    }
}
