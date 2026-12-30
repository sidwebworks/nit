//! What co-review has learned from what the reviewer did with its proposals in this repository,
//! for Settings to show and forget. It stays in nit's store on this machine.

use axum::extract::{Query, State};
use nit_ai::learned::Learned;
use nit_app::store::FindingGroup;
use nit_app::types::now_ms;
use serde_json::json;

use super::api::{internal, ok, ApiResult};
use super::state::{AppState, Shared};

/// What outcomes are remembered by: the repository as config.toml names it, else its path, so
/// every branch and worktree of one repository learns together.
pub(super) fn repo_key(s: &AppState) -> String {
    s.repo.clone()
}

/// What this repository's outcomes teach now: what Settings shows, and the text the co-review
/// prompt carries.
pub(super) fn learned_now(s: &AppState) -> Result<Learned, nit_app::store::StoreError> {
    let all = s.store.outcomes(&repo_key(s))?;
    Ok(nit_ai::learned::learned(&all, now_ms()))
}

pub(super) async fn learned(State(s): State<Shared>) -> ApiResult {
    ok(learned_now(&s).map_err(internal)?)
}

/// `DELETE /learned`: forgets all that was learned in this repository.
pub(super) async fn forget(State(s): State<Shared>) -> ApiResult {
    s.store.forget_outcomes(&repo_key(&s)).map_err(internal)?;
    ok(json!({"ok": true}))
}

/// `DELETE /learned/dismissals?label=&severity=&fileKind=`: forgets the dismissals of one group
/// of findings.
pub(super) async fn forget_dismissals(
    State(s): State<Shared>,
    Query(group): Query<FindingGroup>,
) -> ApiResult {
    s.store
        .forget_dismissals(&repo_key(&s), &group)
        .map_err(internal)?;
    ok(json!({"ok": true}))
}
