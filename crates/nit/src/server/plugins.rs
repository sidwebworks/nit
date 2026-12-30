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

use super::api::{fail, ok, ApiResult};
use super::state::Shared;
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
    let list = tokio::task::spawn_blocking(move || plugins.list())
        .await
        .map_err(|e| fail(500, e.to_string()))?;
    ok(PluginList { plugins: list })
}

/// `/api/plugins`: your plugins and their commands.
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
    let run = plugins
        .run(&body.command, &s.id, traceparent.as_deref(), publish)
        .map_err(|e| fail(404, e.0))?;
    ok(json!({ "run": run }))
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

/// Opens a plugin's plugin.lua in your editor: at the line its error is on, when it can't be read.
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

#[cfg(test)]
mod tests {
    use super::*;
    use nit_plugins::{Command, PluginInfo, PluginState, When};

    /// `/api/plugins`, as the command palette reads it.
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
            }]})
        );
    }
}
