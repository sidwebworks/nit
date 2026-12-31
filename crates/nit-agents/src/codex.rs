//! Codex, through `codex app-server`: JSON-RPC over stdio. One process per driver serves every
//! session; its frames are routed by thread id. Only the messages nit uses are spoken here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::agent::{
    target_of, Access, AgentDriver, AgentError, AgentEvent, AgentSession, Auth, Credential,
    Decision, Effort, Failure, FailureClass, Item, ItemKind, Model, Outcome, Probe, Request,
    RequestId, SessionConfig, Status, Turn, Usage,
};
use crate::rpc::{lock, next_frame, Frames, Rpc, Waiting, NO_METHOD};
use crate::transport::{wire, ChildTransport, Launch, Spawner, TransportError};

/// The `codex` versions the transcripts were recorded against.
const TESTED: &str = "0.169.";

pub struct CodexDriver {
    spawn: Spawner,
    /// The app-server sessions share, started on the first `open`. A key is the server's
    /// environment, so another credential gets a server of its own.
    server: tokio::sync::Mutex<Option<Arc<Connection>>>,
}

impl CodexDriver {
    #[must_use]
    pub fn new() -> Self {
        Self::with_spawner(ChildTransport::spawner())
    }

    /// A driver whose agent is whatever `spawn` returns: a recorded transcript, in tests.
    #[must_use]
    pub fn with_spawner(spawn: Spawner) -> Self {
        Self {
            spawn,
            server: tokio::sync::Mutex::new(None),
        }
    }

    async fn server(
        &self,
        credential: &Credential,
        config_dir: Option<&Path>,
    ) -> Result<Arc<Connection>, AgentError> {
        let mut server = self.server.lock().await;
        let reusable = |c: &&Arc<Connection>| {
            !c.rpc.out.is_closed()
                && c.credential == *credential
                && c.config_dir.as_deref() == config_dir
        };
        if let Some(live) = server.as_ref().filter(reusable) {
            return Ok(Arc::clone(live));
        }
        let started = Connection::start(&self.spawn, credential, config_dir).await?;
        *server = Some(Arc::clone(&started));
        Ok(started)
    }
}

impl Default for CodexDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl AgentDriver for CodexDriver {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn name(&self) -> &'static str {
        "Codex"
    }

    async fn probe(&self) -> Probe {
        // Its own short-lived server: a probe leaves nothing running.
        let server = match Connection::start(&self.spawn, &Credential::External, None).await {
            Ok(server) => server,
            Err(AgentError::Transport(e @ TransportError::NotInstalled { .. })) => {
                return Probe::missing(e.to_string())
            }
            Err(e) => return Probe::unknown(e.to_string()),
        };
        // "nit/0.169.0 (Mac OS 26.3.1; arm64) ...": the server reports its own version there.
        let version = server.hello["userAgent"]
            .as_str()
            .and_then(|agent| agent.split_whitespace().next()?.split_once('/'))
            .map(|(_, version)| version.to_owned());
        let auth = match server
            .rpc
            .call("account/read", json!({"refreshToken": false}))
            .await
        {
            Ok(read) => match read["account"]["type"].as_str() {
                Some(method) => Auth::SignedIn {
                    method: method.to_owned(),
                },
                None if read["requiresOpenaiAuth"] == true => Auth::SignedOut,
                None => Auth::Unknown,
            },
            Err(_) => Auth::Unknown,
        };
        let models = match server.rpc.call("model/list", json!({})).await {
            Ok(list) => list["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["hidden"] != true)
                .filter_map(|m| {
                    let id = m["id"].as_str()?;
                    Some(Model {
                        id: id.to_owned(),
                        name: m["displayName"].as_str().unwrap_or(id).to_owned(),
                    })
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        let note = match &version {
            Some(v) if !v.starts_with(TESTED) => {
                Some(format!("nit is tested with codex {TESTED}x; this is {v}"))
            }
            _ => None,
        };
        Probe {
            installed: true,
            version,
            auth,
            models,
            note,
        }
    }

    async fn open(&self, config: SessionConfig) -> Result<Box<dyn AgentSession>, AgentError> {
        let server = self
            .server(&config.credential, config.config_dir.as_deref())
            .await?;
        let mut params = json!({
            "cwd": config.cwd,
            // Reading, anything Codex would change is asked first, and nit says no.
            "approvalPolicy": match config.access {
                Access::ReadOnly => "untrusted",
                Access::Edit => "on-request",
            },
            "sandbox": match config.access {
                Access::ReadOnly => "read-only",
                Access::Edit => "workspace-write",
            },
            "config": own_config(&server, &config).await?,
        });
        if !config.instructions.is_empty() {
            params["developerInstructions"] = json!(config.instructions);
        }
        if let Some(model) = &config.model {
            params["model"] = json!(model);
        }
        let started = match &config.resume {
            Some(id) => {
                params["threadId"] = json!(id);
                server.rpc.call("thread/resume", params).await?
            }
            None => server.rpc.call("thread/start", params).await?,
        };
        let thread = started["thread"]["id"]
            .as_str()
            .ok_or_else(|| AgentError::Protocol("thread/start returned no thread id".into()))?
            .to_owned();

        let shared = Arc::new(Shared::default());
        let (frames_tx, frames) = mpsc::unbounded_channel();
        server
            .lock_routes()
            .insert(thread.clone(), frames_tx.clone());
        let (events_tx, events) = mpsc::channel(256);
        let reader = Reader {
            shared: Arc::clone(&shared),
            out: server.rpc.out.downgrade(),
            events: events_tx,
            structured: config.output.is_some(),
            answer: None,
            changes: HashMap::new(),
        };
        tokio::spawn(reader.run(frames));
        Ok(Box::new(CodexSession {
            server,
            thread,
            route: frames_tx,
            config,
            shared,
            events,
        }))
    }
}

/// What a thread of nit's sets over the user's own Codex config: no MCP server but nit's, no
/// `notify` command, and no `AGENTS.md` from the checkout, which a pull request can rewrite.
/// Codex layers this over the user's config table by table, so each of their servers is turned
/// off by name, as `config/read` lists them for the checkout. nit's temporary server has its own
/// name, so Codex does not merge it with a user server registered as `nit` (which may be stdio).
///
/// No tool of Codex's own that reads files, either: its sandbox limits writes, never reads, so
/// a shell (even `cat`, which runs without asking) or `view_image` reads the whole disk. Codex
/// reads through nit's tools and edits with `apply_patch`. A subagent could load a role's config
/// that turns them back on, and a browser opens `file://` URLs.
async fn own_config(server: &Connection, config: &SessionConfig) -> Result<Value, AgentError> {
    let theirs = server
        .rpc
        .call("config/read", json!({"cwd": config.cwd}))
        .await?;
    let mut servers: serde_json::Map<String, Value> = theirs["config"]["mcp_servers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| (name.clone(), json!({"enabled": false})))
        .collect();
    if let Some(tools) = &config.tools {
        // nit's tools only read; asking before each call would only stall the turn. A name other
        // than `nit` keeps Codex from merging this into the user's own `nit` server.
        servers.insert(
            "nit-review".into(),
            json!({
                "enabled": true,
                "url": tools.url,
                "http_headers": {"Authorization": format!("Bearer {}", tools.token)},
                "enabled_tools": tools.names,
                "default_tools_approval_mode": "approve",
                "startup_timeout_sec": 10,
                "tool_timeout_sec": 60,
            }),
        );
    }
    // The checkout's own `.codex/` (hooks, profiles, settings) is the pull request's to write.
    // Marked untrusted here, Codex loads none of it, whatever trust the user gave the folder.
    let projects: serde_json::Map<String, Value> =
        [Some(config.cwd.clone()), config.cwd.canonicalize().ok()]
            .into_iter()
            .flatten()
            .map(|dir| {
                (
                    dir.to_string_lossy().into_owned(),
                    json!({"trust_level": "untrusted"}),
                )
            })
            .collect();
    Ok(json!({
        "projects": projects,
        "mcp_servers": servers,
        "notify": [],
        "project_doc_max_bytes": 0,
        "features": {
            "shell_tool": false,
            "unified_exec": false,
            "view_image": false,
            "multi_agent": false,
            "multi_agent_v2": false,
            "browser_use": false,
            "computer_use": false,
        },
    }))
}

/// One running `codex app-server`.
struct Connection {
    rpc: Rpc,
    routes: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>,
    /// What `initialize` answered.
    hello: Value,
    credential: Credential,
    /// The login folder the server was started with (`CODEX_HOME`).
    config_dir: Option<PathBuf>,
}

/// The model provider a saved key runs on. Codex's own provider bills its login and ignores a
/// key in the environment; this one is the same API, paid with `OPENAI_API_KEY`.
const KEY_PROVIDER: &str = r#"model_providers.nit_openai={name="OpenAI",base_url="https://api.openai.com/v1",env_key="OPENAI_API_KEY",wire_api="responses"}"#;

impl Connection {
    async fn start(
        spawn: &Spawner,
        credential: &Credential,
        config_dir: Option<&Path>,
    ) -> Result<Arc<Self>, AgentError> {
        let mut launch = Launch {
            program: "codex".into(),
            args: vec!["app-server".into()],
            cwd: None,
            env: Vec::new(),
        };
        if let Credential::Key(key) = credential {
            launch.args.extend(
                ["-c", KEY_PROVIDER, "-c", r#"model_provider="nit_openai""#].map(str::to_owned),
            );
            launch.env.push(("OPENAI_API_KEY".into(), key.clone()));
        }
        if let Some(home) = config_dir {
            launch
                .env
                .push(("CODEX_HOME".into(), home.to_string_lossy().into_owned()));
        }
        let wire = wire(spawn(&launch)?);
        let rpc = Rpc::new(wire.out, Frames::CODEX, "codex");
        let routes: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>> = Arc::default();
        tokio::spawn(route(wire.inbound, rpc.waiting(), Arc::clone(&routes)));
        let mut connection = Self {
            rpc,
            routes,
            hello: Value::Null,
            credential: credential.clone(),
            config_dir: config_dir.map(Path::to_path_buf),
        };
        connection.hello =
            connection.rpc.call("initialize", json!({"clientInfo": {"name": "nit", "title": "nit", "version": env!("CARGO_PKG_VERSION")}})).await?;
        connection.rpc.send(&json!({"method": "initialized"}))?;
        Ok(Arc::new(connection))
    }

    fn lock_routes(&self) -> MutexGuard<'_, HashMap<String, mpsc::UnboundedSender<Value>>> {
        lock(&self.routes)
    }
}

/// Sends each frame where it belongs: an answer to the call waiting for it, anything about a
/// thread to that thread's session. When the server goes away every session hears it once.
async fn route(
    mut inbound: mpsc::UnboundedReceiver<Result<String, TransportError>>,
    calls: Waiting,
    routes: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>,
) {
    let lost = loop {
        let frame = match next_frame(&mut inbound).await {
            Ok(frame) => frame,
            Err(lost) => break lost,
        };
        let is_answer = frame.get("method").is_none();
        if is_answer {
            calls.settle(&frame);
            continue;
        }
        let params = &frame["params"];
        let Some(thread) = params["threadId"]
            .as_str()
            .or_else(|| params["thread"]["id"].as_str())
        else {
            continue;
        };
        let mut routes = lock(&routes);
        if let Some(session) = routes.get(thread) {
            if session.send(frame.clone()).is_err() {
                routes.remove(thread);
            }
        }
    };
    calls.close();
    for (_, session) in lock(&routes).drain() {
        let _ = session.send(json!({"method": "nit/lost", "params": {"message": lost}}));
    }
}

#[derive(Default)]
struct Shared {
    turn: Mutex<TurnState>,
}

impl Shared {
    fn turn(&self) -> MutexGuard<'_, TurnState> {
        lock(&self.turn)
    }
}

#[derive(Default)]
struct TurnState {
    running: bool,
    /// The running turn's id, once `turn/start` has answered.
    id: Option<String>,
    /// Server requests waiting for `respond`, by nit's id, with the JSON-RPC id to answer.
    pending: HashMap<RequestId, Value>,
}

struct CodexSession {
    server: Arc<Connection>,
    thread: String,
    /// This session's route, to tell it from a newer session's on the same thread.
    route: mpsc::UnboundedSender<Value>,
    config: SessionConfig,
    shared: Arc<Shared>,
    events: mpsc::Receiver<AgentEvent>,
}

#[async_trait]
impl AgentSession for CodexSession {
    async fn prompt(&mut self, turn: Turn) -> Result<(), AgentError> {
        {
            let mut state = self.shared.turn();
            if state.running {
                return Err(AgentError::Busy);
            }
            state.running = true;
            state.id = None;
        }
        let mut params = json!({
            "threadId": self.thread,
            "input": [{"type": "text", "text": turn.text, "text_elements": []}],
        });
        if let Some(schema) = &self.config.output {
            params["outputSchema"] = schema.clone();
        }
        if let Some(effort) = self.config.effort {
            params["effort"] = json!(match effort {
                Effort::Low => "low",
                Effort::Medium => "medium",
                Effort::High => "high",
                Effort::XHigh | Effort::Max => "xhigh",
            });
        }
        if self.config.access == Access::Edit {
            // Workspace-write also lets Codex write to /tmp and $TMPDIR. nit's edits stay in cwd.
            params["sandboxPolicy"] = json!({
                "type": "workspaceWrite",
                "writableRoots": [],
                "networkAccess": false,
                "excludeSlashTmp": true,
                "excludeTmpdirEnvVar": true,
            });
        }
        match self.server.rpc.call("turn/start", params).await {
            Ok(started) => {
                let mut state = self.shared.turn();
                // Unless the turn has already ended, or turn/started got here first.
                if state.running && state.id.is_none() {
                    state.id = started["turn"]["id"].as_str().map(str::to_owned);
                }
                Ok(())
            }
            Err(e) => {
                self.shared.turn().running = false;
                Err(e)
            }
        }
    }

    fn events(&mut self) -> &mut mpsc::Receiver<AgentEvent> {
        &mut self.events
    }

    async fn respond(&mut self, request: RequestId, decision: Decision) -> Result<(), AgentError> {
        let Some(id) = self.shared.turn().pending.remove(&request) else {
            return Err(AgentError::UnknownRequest(request));
        };
        let decision = match decision {
            Decision::Once => "accept",
            Decision::Always => "acceptForSession",
            Decision::Reject => "decline",
        };
        self.server
            .rpc
            .send(&json!({"id": id, "result": {"decision": decision}}))
    }

    async fn interrupt(&mut self) -> Result<bool, AgentError> {
        let turn = {
            let state = self.shared.turn();
            match (&state.id, state.running) {
                (Some(id), true) => id.clone(),
                _ => return Ok(false),
            }
        };
        match self
            .server
            .rpc
            .call(
                "turn/interrupt",
                json!({"threadId": self.thread, "turnId": turn}),
            )
            .await
        {
            Ok(_) => Ok(true),
            // It finished between our look and Codex's.
            Err(AgentError::Protocol(_)) if !self.shared.turn().running => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn native_id(&self) -> Option<&str> {
        Some(&self.thread)
    }
}

impl Drop for CodexSession {
    fn drop(&mut self) {
        // The server outlives the session; a running turn of its does not.
        let mut routes = self.server.lock_routes();
        if routes
            .get(&self.thread)
            .is_some_and(|route| route.same_channel(&self.route))
        {
            routes.remove(&self.thread);
        }
        drop(routes);
        let state = self.shared.turn();
        if let (Some(turn), true) = (&state.id, state.running) {
            let _ = self.server.rpc.request(
                "turn/interrupt",
                &json!({"threadId": self.thread, "turnId": turn}),
                None,
            );
        }
    }
}

/// Turns one thread's frames into nit's events.
struct Reader {
    shared: Arc<Shared>,
    /// Weak, so the driver dropping the server is what stops it.
    out: mpsc::WeakUnboundedSender<String>,
    events: mpsc::Sender<AgentEvent>,
    /// The session has an output schema: the final answer is its structured result.
    structured: bool,
    /// The last agent message of the turn.
    answer: Option<String>,
    /// The paths each file change of the turn writes: its approval request names only the item.
    changes: HashMap<String, Vec<String>>,
}

impl Reader {
    async fn run(mut self, mut frames: mpsc::UnboundedReceiver<Value>) {
        while let Some(frame) = frames.recv().await {
            for event in self.read(&frame) {
                if self.events.send(event).await.is_err() {
                    return;
                }
            }
        }
    }

    fn read(&mut self, frame: &Value) -> Vec<AgentEvent> {
        let params = &frame["params"];
        let method = frame["method"].as_str().unwrap_or_default();
        if frame.get("id").is_some() {
            return self
                .asked(method, &frame["id"], params)
                .into_iter()
                .collect();
        }
        match method {
            "item/started" => self.item(&params["item"], false).into_iter().collect(),
            "item/completed" => self.item(&params["item"], true).into_iter().collect(),
            "item/agentMessage/delta" => {
                match (params["itemId"].as_str(), params["delta"].as_str()) {
                    (Some(item), Some(text)) => vec![AgentEvent::Delta {
                        item: item.to_owned(),
                        text: text.to_owned(),
                    }],
                    _ => Vec::new(),
                }
            }
            "thread/tokenUsage/updated" => {
                // Resuming replays the last turn's usage before this turn has an id.
                let ours = self.shared.turn().id.as_deref() == params["turnId"].as_str();
                let last = &params["tokenUsage"]["last"];
                let tokens = |key: &str| last[key].as_u64().unwrap_or(0);
                if ours {
                    vec![AgentEvent::Usage(Usage {
                        input_tokens: tokens("inputTokens"),
                        output_tokens: tokens("outputTokens"),
                        cache_read_tokens: tokens("cachedInputTokens"),
                        cache_write_tokens: tokens("cacheWriteInputTokens"),
                    })]
                } else {
                    Vec::new()
                }
            }
            "serverRequest/resolved" => {
                // Answered or abandoned by Codex itself; `respond` has nothing left to do.
                if let Some(id) = params["requestId"].as_u64() {
                    self.shared.turn().pending.remove(&id.to_string());
                }
                Vec::new()
            }
            "turn/started" => {
                // Frames of the turn can be read before `prompt` sees turn/start's answer.
                let mut state = self.shared.turn();
                if state.running {
                    state.id = params["turn"]["id"].as_str().map(str::to_owned);
                }
                Vec::new()
            }
            "turn/completed" => self.completed(&params["turn"]).into_iter().collect(),
            "nit/lost" => self
                .lost(params["message"].as_str().unwrap_or_default())
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    fn item(&mut self, item: &Value, completed: bool) -> Option<AgentEvent> {
        let id = item["id"].as_str()?.to_owned();
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        let kind = match item["type"].as_str()? {
            "agentMessage" => {
                if completed {
                    self.answer = Some(text("text"));
                }
                ItemKind::Text(text("text"))
            }
            "reasoning" => {
                let summary = item["summary"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str);
                let summary = summary.collect::<Vec<_>>().join("\n");
                // Codex sends no summary unless asked for one; there is nothing to show then.
                if !completed || summary.is_empty() {
                    return None;
                }
                ItemKind::Reasoning(summary)
            }
            "commandExecution" => ItemKind::Tool {
                name: "shell".into(),
                target: text("command"),
            },
            "fileChange" => {
                let paths: Vec<String> = item["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|change| change["path"].as_str().map(str::to_owned))
                    .collect();
                let path = paths.first().cloned().unwrap_or_default();
                if completed {
                    self.changes.remove(&id);
                } else {
                    self.changes.insert(id.clone(), paths);
                }
                ItemKind::Edit { path }
            }
            "mcpToolCall" => ItemKind::Tool {
                name: text("tool"),
                target: target_of(&item["arguments"]),
            },
            "webSearch" => ItemKind::Tool {
                name: "web search".into(),
                target: text("query"),
            },
            _ => return None,
        };
        let status = match (completed, item["status"].as_str()) {
            (false, _) => Status::Running,
            (true, Some("failed" | "declined")) => Status::Failed,
            (true, _) => Status::Done,
        };
        Some(AgentEvent::Item(Item { id, kind, status }))
    }

    fn asked(&mut self, method: &str, id: &Value, params: &Value) -> Option<AgentEvent> {
        let (action, resources) = match method {
            "item/commandExecution/requestApproval" => (
                params["command"].as_str().unwrap_or("a command").to_owned(),
                Vec::new(),
            ),
            "item/fileChange/requestApproval" => {
                let mut paths = params["itemId"]
                    .as_str()
                    .and_then(|item| self.changes.get(item))
                    .cloned()
                    .unwrap_or_default();
                // Asking for a whole directory to become writable.
                paths.extend(params["grantRoot"].as_str().map(str::to_owned));
                ("write files".to_owned(), paths)
            }
            // nit asks the user nothing else mid-turn; Codex is told so and carries on.
            _ => {
                let why = "nit does not handle this request";
                let refusal = Frames::CODEX.refuse(id, NO_METHOD, why);
                if let Some(out) = self.out.upgrade() {
                    let _ = out.send(refusal.to_string());
                }
                return None;
            }
        };
        let request = id
            .as_u64()
            .map_or_else(|| id.to_string(), |n| n.to_string());
        self.shared
            .turn()
            .pending
            .insert(request.clone(), id.clone());
        Some(AgentEvent::Request(Request {
            id: request,
            action,
            resources,
        }))
    }

    fn completed(&mut self, turn: &Value) -> Option<AgentEvent> {
        {
            let mut state = self.shared.turn();
            if !std::mem::take(&mut state.running) {
                return None;
            }
            state.id = None;
            state.pending.clear();
        }
        let answer = self.answer.take();
        let (mut status, mut failure) = match turn["status"].as_str() {
            Some("completed") => (Status::Done, None),
            Some("interrupted") => (Status::Stopped, None),
            _ => (Status::Failed, Some(turn_failure(&turn["error"]))),
        };
        let mut structured = None;
        if self.structured && status == Status::Done {
            if let Some(Ok(value)) = answer.as_deref().map(serde_json::from_str::<Value>) {
                structured = Some(value);
            } else {
                status = Status::Failed;
                failure = Some(Failure::new(
                    FailureClass::Invalid,
                    "Codex's answer wasn't the structured result nit asked for. Try again.",
                ));
            }
        }
        Some(AgentEvent::Done(Outcome {
            status,
            failure,
            structured,
            reusable: true,
            cost_usd: None,
        }))
    }

    fn lost(&mut self, message: &str) -> Option<AgentEvent> {
        if !std::mem::take(&mut self.shared.turn().running) {
            return None;
        }
        Some(AgentEvent::Done(Outcome::lost(message)))
    }
}

fn turn_failure(error: &Value) -> Failure {
    let info = &error["codexErrorInfo"];
    let code = info
        .as_str()
        .or_else(|| info.as_object()?.keys().next().map(String::as_str));
    // A refused key fails the connection with the API's own status inside the code.
    let http = info
        .as_object()
        .and_then(|o| o.values().next())
        .and_then(|detail| detail["httpStatusCode"].as_u64());
    let class = match (code, http) {
        (_, Some(401 | 403)) => FailureClass::Auth,
        (_, Some(429)) => FailureClass::UsageLimit,
        (code, _) => classify(code),
    };
    Failure::new(
        class,
        error["message"].as_str().unwrap_or("the turn failed"),
    )
}

fn classify(code: Option<&str>) -> FailureClass {
    match code {
        Some("unauthorized") => FailureClass::Auth,
        Some("usageLimitExceeded" | "rateLimitExceeded" | "sessionBudgetExceeded") => {
            FailureClass::UsageLimit
        }
        Some(
            "serverOverloaded"
            | "internalServerError"
            | "httpConnectionFailed"
            | "responseStreamConnectionFailed"
            | "responseStreamDisconnected",
        ) => FailureClass::Provider,
        Some("badRequest" | "modelNotFound" | "contextWindowExceeded") => FailureClass::Invalid,
        Some("sandboxError") => FailureClass::Permission,
        _ => FailureClass::Unknown,
    }
}
