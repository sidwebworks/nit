//! The answers the agents' tools keep, for this review: one is kept by everything an answer rests
//! on, so it is given again only for the same code read the same way. They stay in nit's store on
//! this machine, by repository, and clear themselves when the code, the base or the servers change.

use nit_ai::tools::execute::Executed;
use nit_app::term;
use nit_app::types::now_ms;
use serde_json::Value;

use super::learned::repo_key;
use super::state::AppState;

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

/// A program an agent ran over the tools: a line in nit's log.
pub(super) fn executed(_s: &AppState, run: &Executed) {
    term::step(&run.summary());
}
