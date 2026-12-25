//! One review's routes, served by
//! the daemon under `/r/<id>/` (`daemon.rs` checks the host, origin and sign-in first).
//!
//! Each file here is one part of the page: `state` is what every request about a review reads,
//! `api` is how a handler answers, and the rest are the handlers, by what the page asks about.

pub mod agent;
mod api;
mod code;
mod conflicts;
mod desk;
mod drafts;
mod github;
pub mod intel;
mod learned;
mod live;
pub mod marks;
mod page;
mod rating;
mod review;
pub mod servers;
pub mod settings;
mod state;

use std::future::Future;
use std::time::{Duration, Instant};

use axum::routing::{delete, get, post, put};
use axum::Router;

pub use api::{fail, internal, ok, ApiResult};
pub use code::intel;
pub use page::{asset, boot_script, index, panel};
pub use rating::{kept as kept_rating, rated};
pub use review::{coreview_key, guide_key};
pub use settings::{save_shared, watch_settings};
pub use state::{AppState, Shared};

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
    Router::new()
        .route("/api/review", get(review::review))
        .route("/api/review/patch", get(review::patch))
        .route("/api/review/parts", get(review::patch_parts))
        .route("/api/viewed-text", get(review::viewed_text))
        .route("/api/file", get(review::file))
        .route("/api/image", get(review::image))
        .route("/api/image-diff", get(review::image_diff))
        .route("/api/drafts", put(drafts::save_draft))
        .route("/api/drafts/{id}", delete(drafts::delete_draft))
        .route("/api/drafts/{id}/apply", post(drafts::apply_suggestion))
        .route("/api/drafts/{id}/reply", post(desk::reply))
        .route("/api/drafts/{id}/changes", get(desk::changes))
        .route("/api/desk", get(desk::state))
        .route("/api/revert", post(drafts::revert_change))
        .route("/api/boot.js", get(page::boot_js))
        .route("/api/symbols", get(code::symbols))
        .route("/api/files", get(code::files))
        .route("/api/token-diff", get(code::token_diff))
        .route("/api/impact", get(code::impact))
        .route("/api/rating", get(rating::rating))
        .route("/api/merge", get(code::merge))
        .route("/api/conflicts", get(conflicts::conflicts))
        .route("/api/conflicts/file", get(conflicts::file))
        .route("/api/conflicts/resolve", post(conflicts::resolve))
        .route("/api/conflicts/start-over", post(conflicts::start_over))
        .route("/api/conflicts/generated", post(conflicts::generated_file))
        .route("/api/conflicts/check", post(conflicts::check))
        .route("/api/conflicts/stage", post(conflicts::stage))
        .route("/api/conflicts/merge", post(conflicts::start_merge))
        .route("/api/conflicts/abort", post(conflicts::abort_merge))
        .route("/api/identifiers", get(code::identifiers))
        .route("/api/definition", get(code::definition))
        .route("/api/references", get(code::references))
        .route("/api/hover", get(code::hover))
        .route("/api/package", get(code::package))
        .route("/api/intel/status", get(intel::intel_status))
        .route("/api/introduced", get(intel::introduced_route))
        .route("/api/intel/switch", post(intel::intel_switch))
        .route("/api/intel/install", post(intel::intel_install))
        .route("/api/packages/install", post(intel::install_packages))
        .route("/api/outside", get(code::outside))
        .route("/api/type-definition", get(code::type_definition))
        .route("/api/implementations", get(code::implementations))
        .route("/api/callers", get(code::callers))
        .route(
            "/api/config",
            get(settings::config_list).put(settings::config_set),
        )
        .route("/api/config/open", post(settings::config_open))
        .route("/api/config/schema", get(settings::config_schema))
        .route("/api/search", get(code::search))
        .route("/api/search/removed", get(code::search_removed))
        .route("/api/github", get(github::github_state))
        .route("/api/github/review", post(github::github_review))
        .route(
            "/api/github/threads/{id}/resolve",
            post(github::github_resolve),
        )
        .route(
            "/api/learned",
            get(learned::learned).delete(learned::forget),
        )
        .route("/api/asks", get(drafts::asks))
        .route("/api/asks/{id}", delete(drafts::delete_ask))
        .route("/api/live", get(live::live))
        .route("/api/settings/prefs", put(settings::save_prefs))
        .route("/api/settings/codex-key", put(settings::save_codex_key))
        .route("/api/settings/claude-key", put(settings::save_claude_key))
        .route(
            "/api/settings/github",
            get(settings::github_account).put(settings::save_github_token),
        )
        .route(
            "/api/settings/commands",
            get(settings::commands).put(settings::save_commands),
        )
        .route("/api/open-in-editor", post(settings::open_in_editor))
        .route("/api/reveal", post(settings::reveal))
        .route("/api/settings", put(settings::save_settings))
        .route("/api/ai/runs", get(settings::ai_runs))
        .route("/api/viewed", post(review::set_viewed))
        .merge(agent::routes())
        .fallback(get(page::page))
        .with_state(state)
}
