//! The context store, for this review: the agents' tool answers nit keeps (by everything an
//! answer rests on, so one is given again only for the same code read the same way), and the
//! programs agents ran over the tools (`execute`). Settings shows both and forgets them
//! (`/context`). They stay in nit's store on this machine, by repository.

use axum::extract::State;
use nit_ai::tools::execute::Executed;
use nit_app::term;
use nit_app::types::now_ms;
use serde_json::{json, Value};

use super::api::{internal, ok, ApiResult};
use super::learned::repo_key;
use super::state::{AppState, Shared};

/// What an answer rests on besides its input and the patch ([`nit_ai::tools::Engine::reading`]):
/// nit's version (how it reads), the base the patch is against, and the language servers
/// running, by program (a server's answer differs from nit's own reading, and one still
/// loading leaves a note, so its answer isn't kept).
pub(super) async fn reading(s: &AppState) -> Option<String> {
    let mut servers = Vec::new();
    for server in s.intel.now() {
        if let Some(program) = server.running().await {
            servers.push(format!("{}={program}", server.id()));
        }
    }
    servers.sort();
    Some(format!(
        "nit {}\nbase {}\nservers {}",
        crate::this_nit::VERSION,
        s.merge_base(),
        servers.join(",")
    ))
}

/// The answer kept under `key`. A store that fails is a miss: the answer is worked out again.
pub(super) fn recall(s: &AppState, key: &str) -> Option<Value> {
    s.store
        .fact(&repo_key(s), key, now_ms())
        .unwrap_or_else(|e| {
            term::warn(&format!("The context store couldn't read an answer: {e}"));
            None
        })
}

pub(super) fn remember(s: &AppState, key: &str, answer: &Value) {
    if let Err(e) = s.store.keep_fact(&repo_key(s), key, answer, now_ms()) {
        term::warn(&format!("The context store couldn't keep an answer: {e}"));
    }
}

/// A program an agent ran: a line in nit's log, and kept for Settings.
pub(super) fn executed(s: &AppState, run: &Executed) {
    term::step(&run.summary());
    let kept = serde_json::to_value(run).unwrap_or(Value::Null);
    if let Err(e) = s.store.record_execution(&repo_key(s), &kept, now_ms()) {
        term::warn(&format!("The context store couldn't keep a program: {e}"));
    }
}

/// What Settings shows of the context store: how many answers are kept and their size, and the
/// programs agents ran, newest first.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub(super) struct Context {
    answers: usize,
    bytes: usize,
    #[cfg_attr(test, ts(type = "Array<Executed & { at: number }>"))]
    programs: Vec<Value>,
}

pub(super) async fn context(State(s): State<Shared>) -> ApiResult {
    let repo = repo_key(&s);
    let (answers, bytes) = s.store.facts_kept(&repo).map_err(internal)?;
    let programs = s.store.executions(&repo).map_err(internal)?;
    ok(Context {
        answers,
        bytes,
        programs,
    })
}

/// Forgets the kept answers, `{"what": "programs"}` the programs agents ran instead.
/// `DELETE /context/{what}`: forgets the kept `answers`, or the `programs` agents ran.
pub(super) async fn forget(
    State(s): State<Shared>,
    axum::extract::Path(what): axum::extract::Path<String>,
) -> ApiResult {
    let repo = repo_key(&s);
    match what.as_str() {
        "programs" => s.store.forget_executions(&repo).map_err(internal)?,
        "answers" => s.store.forget_facts(&repo).map_err(internal)?,
        _ => return Err(super::api::fail(404, "only answers and programs are kept")),
    }
    ok(json!({"ok": true}))
}
