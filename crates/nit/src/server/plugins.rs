//! A review page's plugin routes: what plugins offer, running their commands, and their logs.
//! A run's changes go out on the page's live connection as `plugin` events.

use std::sync::Arc;

use std::fmt::Write as _;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::api::{fail, ok, ApiError, ApiResult};
use super::state::Shared;
use nit_app::conf::file::ConfigFile;
use nit_app::term;
use nit_app::types::{LiveEvent, PluginRun};
use nit_plugins::Publish;

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/plugins", get(list))
        .route("/plugins/spans", post(spans))
        .route("/plugins/{name}/log", get(log))
        .route("/plugins/{name}/on", put(turn_on))
        .route("/plugins/folder", post(open_folder))
        .route("/plugins/{name}/folder", post(open_plugin_folder))
        .route("/plugins/{name}/source", post(open_source))
}

/// Starting a command's run: it needs an `Idempotency-Key`.
pub(super) fn keyed_routes() -> Router<Shared> {
    Router::new().route("/plugins/runs", post(run))
}

/// Each plugin with its commands. A changed spec is read again, which runs Lua: off the
/// request's thread.
async fn list(State(s): State<Shared>) -> ApiResult {
    let plugins = Arc::clone(&s.plugins);
    let list = tokio::task::spawn_blocking(move || {
        let mut all = plugins.list();
        all.extend(plugins.core_plugins());
        all
    })
    .await
    .map_err(|e| fail(500, e.to_string()))?;
    // The values saved for each of your plugins' options, for the editor to show.
    let config = ConfigFile::shared().get().config.clone();
    let mut list = list;
    for plugin in list.iter_mut().filter(|p| !p.core) {
        plugin.values = config
            .plugins
            .get(&plugin.name)
            .map_or_else(Default::default, |p| {
                p.options
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            });
    }
    ok(PluginList { plugins: list })
}

/// `/plugins`: your plugins and their commands, then those bundled with nit.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct PluginList {
    plugins: Vec<nit_plugins::PluginInfo>,
}

#[derive(Deserialize)]
struct Run {
    command: String,
    /// W3C: the page's span for the run, whose trace the run joins.
    traceparent: Option<String>,
}

/// Starts a command: the run at once, how it goes and ends on the live connection.
async fn run(State(s): State<Shared>, headers: HeaderMap, Json(body): Json<Run>) -> ApiResult {
    let plugins = Arc::clone(&s.plugins);
    // The header, as tracing tools send it; the body, as the page does.
    let traceparent = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(body.traceparent);
    let page = Arc::downgrade(&s);
    let publish: Publish = Arc::new(move |run: &PluginRun| {
        if let Some(s) = page.upgrade() {
            s.publish(&LiveEvent::Plugin { run: run.clone() });
        }
    });
    let context = Arc::new(review_context(&s).await);
    let run = plugins
        .run_with_review(
            &body.command,
            &s.id,
            traceparent.as_deref(),
            publish,
            Some(context),
        )
        .map_err(|e| fail(404, e.0))?;
    ok(json!({ "run": run }))
}

/// What a plugin command can see of the review: its branch, base and files.
pub(super) async fn review_context(s: &super::state::AppState) -> nit_plugins::ReviewContext {
    let patch = s.files(false).await;
    let whole = patch.whole().await;
    nit_plugins::ReviewContext {
        repo: s.root.display().to_string(),
        branch: s.branch.clone(),
        base: s.base.clone(),
        merge_base: s.merge_base().to_string(),
        files: nit_code::patch::changed_paths(&whole),
    }
}

/// `checks.run`: the changed files to check; all of them when not given.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ChecksInput {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub paths: Option<Vec<String>>,
}

/// `checks.run`: runs the plugins' checks over the files the review changes, or those of them
/// `paths` names.
pub(super) async fn run_checks(s: Shared, input: ChecksInput) -> Result<CheckAnswer, ApiError> {
    let plugins = Arc::clone(&s.plugins);
    let patch = s.files(false).await;
    let whole = patch.whole().await;
    let context = Arc::new(nit_plugins::ReviewContext {
        repo: s.root.display().to_string(),
        branch: s.branch.clone(),
        base: s.base.clone(),
        merge_base: s.merge_base().to_string(),
        files: nit_code::patch::changed_paths(&whole),
    });
    let root = s.root.clone();
    let for_inputs = Arc::clone(&whole);
    let mut files = tokio::task::spawn_blocking(move || check_inputs(&root, &for_inputs))
        .await
        .map_err(|e| fail(500, e.to_string()))?;
    if let Some(paths) = &input.paths {
        files.retain(|f| paths.contains(&f.path));
    }
    let findings = plugins.run_checks(&s.id, context, files).await;
    Ok(CheckAnswer { findings })
}

/// `checks.run`: what the plugins' checks found in the changed files.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct CheckAnswer {
    findings: Vec<nit_plugins::CheckFinding>,
}

/// The changed files of `patch`, read from `root` at their new side: path, text and changed lines.
fn check_inputs(root: &std::path::Path, patch: &str) -> Vec<nit_plugins::CheckInput> {
    let mut out = vec![];
    for file in nit_code::patch::parse(patch) {
        if file.kind == nit_code::patch::Kind::Deleted {
            continue;
        }
        let (mut lines, _) = nit_code::patch::changed_lines(&file);
        lines.sort_unstable();
        lines.dedup();
        if lines.is_empty() {
            continue;
        }
        let Ok(full) = nit_repo::git::safe_path(root, &file.name) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 2 << 20 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else {
            continue;
        };
        out.push(nit_plugins::CheckInput {
            path: file.name,
            text,
            lines,
        });
    }
    out
}

async fn log(State(s): State<Shared>, Path(name): Path<String>) -> ApiResult {
    let lines = s
        .plugins
        .log_of(&name)
        .ok_or_else(|| fail(404, format!("there's no plugin \"{name}\"")))?;
    ok(PluginLog { lines })
}

/// `/api/plugins/{name}/log`: what a plugin wrote, the oldest first.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct PluginLog {
    lines: Vec<nit_plugins::LogLine>,
}

/// Turns a plugin that crashed too often back on.
async fn turn_on(State(s): State<Shared>, Path(name): Path<String>) -> ApiResult {
    ok(json!({ "on": s.plugins.turn_on(&name) }))
}

fn no_plugin(name: &str) -> super::api::ApiError {
    fail(404, format!("there's no plugin \"{name}\""))
}

fn reveal(path: &std::path::Path) -> Result<(), super::api::ApiError> {
    crate::opener::reveal(path)
        .map_err(|e| fail(500, format!("Couldn't open the file manager: {e}")))
}

/// Shows the plugins folder in your file manager, made first when there's none: where a plugin goes.
async fn open_folder(State(s): State<Shared>) -> ApiResult {
    let dir = s.plugins.dir();
    std::fs::create_dir_all(dir)
        .map_err(|e| fail(500, format!("Couldn't make {}: {e}", term::tilde(dir))))?;
    reveal(dir)?;
    ok(json!({ "ok": true }))
}

/// Shows one plugin's folder in your file manager.
async fn open_plugin_folder(State(s): State<Shared>, Path(name): Path<String>) -> ApiResult {
    reveal(&s.plugins.folder_of(&name).ok_or_else(|| no_plugin(&name))?)?;
    ok(json!({ "ok": true }))
}

/// Opens a plugin's manifest or source in your editor: at the line its error is on, when it can't be read.
async fn open_source(State(s): State<Shared>, Path(name): Path<String>) -> ApiResult {
    let (file, line) = s.plugins.source_of(&name).ok_or_else(|| no_plugin(&name))?;
    nit_repo::config::open_in_editor(&s.root, &file, line)
        .await
        .map_err(|e| fail(502, e))?;
    ok(json!({ "ok": true }))
}

/// A span the page's Effect code finished, as `web/modules/plugins/plugins-service.ts` reports it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageSpan {
    name: String,
    trace_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    duration_ms: f64,
    /// It ended in failure: the failure's words.
    failure: Option<String>,
    #[serde(default)]
    attributes: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Spans {
    spans: Vec<PageSpan>,
}

/// The page's spans, printed for `nit --debug` beside the lines of the runs they started; dropped
/// when nobody watches. Says whether anyone does.
async fn spans(State(s): State<Shared>, Json(body): Json<Spans>) -> ApiResult {
    let plugins = Arc::clone(&s.plugins);
    for span in body.spans.iter().take(SPANS_AT_ONCE) {
        plugins.debug_line(&said(span));
    }
    ok(json!({ "debug": plugins.debugging() }))
}

const SPANS_AT_ONCE: usize = 100;

fn said(span: &PageSpan) -> String {
    let outcome = span
        .failure
        .as_deref()
        .map_or_else(|| "ok".to_string(), |f| format!("failed: {f}"));
    let mut line = format!(
        "span {} · {:.0} ms · {outcome} · trace {} · span {}",
        span.name, span.duration_ms, span.trace_id, span.span_id
    );
    if let Some(parent) = &span.parent_span_id {
        let _ = write!(line, " · parent {parent}");
    }
    for (key, value) in &span.attributes {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_string);
        let _ = write!(line, " · {key}={value}");
    }
    // One line each, whatever the page sent.
    line.replace(['\n', '\r'], " ")
}

/// A forge plugin's failure as the problem the page is told (`plans/plugin-api.md`).
pub(crate) fn forge_refusal(e: &nit_plugins::ForgeError) -> ApiError {
    use nit_app::types::PluginFaultKind as K;
    use nit_plugins::ForgeError as E;
    let plugin_failed = |why: &str| fail(502, why).code("plugin_failed").transient(false);
    match e {
        E::Fault(fault) => {
            let detail = fault.message.as_str();
            match fault.kind {
                K::SignedOut => fail(401, detail).signed_out(),
                K::Forbidden => fail(403, detail),
                K::NotFound => fail(404, detail),
                K::RateLimited => {
                    let refused = fail(429, detail);
                    match fault.retry_at {
                        Some(at) => {
                            let ms = u64::try_from(at - nit_app::types::now_ms()).unwrap_or(0);
                            refused.retry_after(ms.div_ceil(1000).max(1))
                        }
                        None => refused,
                    }
                }
                K::Offline => fail(503, detail).code("offline"),
                K::Unavailable => fail(503, detail),
                K::TooLong => fail(504, detail),
                K::Invalid | K::Failed | K::Stopped => plugin_failed(detail),
            }
        }
        E::NotProvided(why) => fail(501, why.as_str()).code("not_provided"),
        E::BadAnswer(why) | E::Failed(why) => plugin_failed(why),
    }
}

/// Whether nit's own code answers in the plugin's place: the forge doesn't provide the method, or
/// the plugin has no sign-in yet (nit's own may have a newer one).
pub(crate) fn use_own(e: &nit_plugins::ForgeError) -> bool {
    match e {
        nit_plugins::ForgeError::NotProvided(_) => true,
        nit_plugins::ForgeError::Fault(fault) => {
            fault.kind == nit_app::types::PluginFaultKind::SignedOut
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_plugins::{Command, PluginInfo, PluginState, When};
    use std::collections::BTreeMap;

    #[test]
    fn a_forge_failure_is_the_problem_its_kind_says() {
        use nit_app::types::{PluginFault, PluginFaultKind as K};
        use nit_plugins::ForgeError as E;
        let raised = |kind, retry_at| {
            forge_refusal(&E::Fault(PluginFault {
                kind,
                message: "GitHub said no".into(),
                retry_at,
            }))
            .problem()
        };
        let signed_out = raised(K::SignedOut, None);
        assert_eq!(
            (signed_out.status, signed_out.code.as_str()),
            (401, "signed_out")
        );
        assert_eq!(signed_out.signed_out, Some(true));
        assert_eq!(signed_out.detail, "GitHub said no");
        let limited = forge_refusal(&E::Fault(PluginFault {
            kind: K::RateLimited,
            message: "slow".into(),
            retry_at: Some(nit_app::types::now_ms() + 30_000),
        }));
        assert_eq!(limited.status.as_u16(), 429);
        assert!(limited.transient);
        assert!(limited.retry_after.is_some_and(|s| (29..=30).contains(&s)));
        assert_eq!(raised(K::Offline, None).code, "offline");
        assert!(raised(K::Unavailable, None).is_transient);
        for broken in [
            raised(K::Failed, None),
            forge_refusal(&E::BadAnswer("not a list".into())).problem(),
            forge_refusal(&E::Failed("attempt to index nil".into())).problem(),
        ] {
            assert_eq!(
                (broken.status, broken.code.as_str()),
                (502, "plugin_failed")
            );
            assert!(!broken.is_transient);
        }
        // nit's own code answers when the plugin can't, or isn't signed in yet; not when it
        // was refused or broke.
        assert!(use_own(&E::NotProvided("no forge handles x".into())));
        assert!(use_own(&E::Fault(PluginFault {
            kind: K::SignedOut,
            message: String::new(),
            retry_at: None,
        })));
        assert!(!use_own(&E::Failed("boom".into())));
        assert!(!use_own(&E::Fault(PluginFault {
            kind: K::Forbidden,
            message: String::new(),
            retry_at: None,
        })));
    }

    /// `/api/plugins`, as the command palette reads it.
    #[test]
    fn check_inputs_read_changed_files_at_their_new_side_with_their_changed_lines() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n// TODO one\n").unwrap();
        let patch = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1,1 +1,2 @@\n fn a() {}\n+// TODO one\n";
        let inputs = check_inputs(dir.path(), patch);
        assert_eq!(
            inputs,
            [nit_plugins::CheckInput {
                path: "a.rs".into(),
                text: "fn a() {}\n// TODO one\n".into(),
                lines: vec![2],
            }]
        );
        let nothing = "diff --git a/gone.rs b/gone.rs\ndeleted file mode 100644\n--- a/gone.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-fn gone() {}\n";
        assert_eq!(check_inputs(dir.path(), nothing).len(), 0);
    }

    #[test]
    fn plugins_are_listed_with_their_state_and_commands() {
        let plugin = PluginInfo {
            name: "linear".into(),
            label: "Linear".into(),
            version: "1.0.0".into(),
            description: String::new(),
            state: PluginState::Off,
            error: Some("Linear failed 3 times in a minute, so nit turned it off.".into()),
            off_at: Some(1_700_000_000_000),
            problems: Vec::new(),
            commands: vec![Command {
                id: "linear.open".into(),
                title: "Open the issue".into(),
                keys: vec!["g l".into()],
                when: When::Review,
            }],
            options: BTreeMap::default(),
            values: BTreeMap::default(),
            kinds: vec![nit_plugins::PluginKind::Command],
            core: false,
        };
        assert_eq!(
            json!(PluginList {
                plugins: vec![plugin]
            }),
            json!({"plugins": [{
                "name": "linear", "label": "Linear", "version": "1.0.0", "description": "",
                "state": "off", "error": "Linear failed 3 times in a minute, so nit turned it off.",
                "offAt": 1_700_000_000_000_i64, "problems": [],
                "commands": [{"id": "linear.open", "title": "Open the issue", "keys": ["g l"], "when": "review"}],
                "options": {},
                "values": {},
                "kinds": ["command"],
                "core": false,
            }]})
        );
    }
}
