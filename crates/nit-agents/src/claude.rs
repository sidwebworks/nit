//! Claude Code, driven through the `claude` executable in stream-json mode, with control requests
//! and responses on the same pipes. It is not a published interface, so [`TESTED`] names the
//! versions the recorded transcripts cover.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::agent::{
    target_of, Access, AgentDriver, AgentError, AgentEvent, AgentSession, Auth, Credential,
    Decision, Effort, Failure, FailureClass, Item, ItemKind, Model, Outcome, Probe, Request,
    RequestId, SessionConfig, Status, ToolServer, Turn, Usage,
};
use crate::rpc::{lock, next_frame};
use crate::transport::{wire, ChildTransport, Launch, Spawner, TransportError, Wire};

/// The `claude` versions the transcripts were recorded against.
const TESTED: &str = "2.1.";
const HANDSHAKE: Duration = Duration::from_secs(30);
/// The tool Claude answers through when a session has an output schema.
const STRUCTURED_OUTPUT: &str = "StructuredOutput";
/// How Claude names the tools of the MCP server nit registers as "nit".
const NIT_TOOLS: &str = "mcp__nit__";

pub struct ClaudeDriver {
    spawn: Spawner,
}

impl ClaudeDriver {
    #[must_use]
    pub fn new() -> Self {
        Self::with_spawner(ChildTransport::spawner())
    }

    /// A driver whose agent is whatever `spawn` returns: a recorded transcript, in tests.
    #[must_use]
    pub fn with_spawner(spawn: Spawner) -> Self {
        Self { spawn }
    }
}

impl Default for ClaudeDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl AgentDriver for ClaudeDriver {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn name(&self) -> &'static str {
        "Claude Code"
    }

    async fn probe(&self) -> Probe {
        let launch = Launch {
            program: "claude".into(),
            args: base_args(),
            cwd: None,
            env: Vec::new(),
        };
        let mut wire = match (self.spawn)(&launch) {
            Ok(transport) => wire(transport),
            Err(e) => return Probe::missing(e.to_string()),
        };
        // `initialize` costs no model call and reports the version, the login and the models.
        let hello = match initialize(&mut wire).await {
            Ok(hello) => hello,
            Err(e) => return Probe::unknown(e.to_string()),
        };
        let version = hello["claude_code_version"].as_str().map(str::to_owned);
        let account = &hello["account"];
        let auth = match account["subscriptionType"]
            .as_str()
            .or_else(|| account["apiProvider"].as_str())
        {
            Some(method) => Auth::SignedIn {
                method: method.to_owned(),
            },
            None => Auth::SignedOut,
        };
        let models = hello["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["value"].as_str()?;
                Some(Model {
                    id: id.to_owned(),
                    name: m["displayName"].as_str().unwrap_or(id).to_owned(),
                })
            })
            .collect();
        let note = match &version {
            Some(v) if !v.starts_with(TESTED) => {
                Some(format!("nit is tested with claude {TESTED}x; this is {v}"))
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
        let mut env: Vec<(String, String)> = match &config.credential {
            Credential::External => Vec::new(),
            Credential::Key(key) => vec![("ANTHROPIC_API_KEY".to_owned(), key.clone())],
        };
        if let Some(home) = &config.config_dir {
            env.push((
                "CLAUDE_CONFIG_DIR".to_owned(),
                home.to_string_lossy().into_owned(),
            ));
        }
        let tools = match &config.tools {
            Some(server) => Some(ToolsFile::write(server).map_err(TransportError::Io)?),
            None => None,
        };
        let launch = Launch {
            program: "claude".into(),
            args: session_args(&config, tools.as_ref().map(|t| t.0.as_path())),
            cwd: Some(config.cwd),
            env,
        };
        let mut wire = wire((self.spawn)(&launch)?);
        initialize(&mut wire).await?;

        let shared = Arc::new(Shared::default());
        if let Some(id) = config.resume {
            // A resumed conversation keeps its id.
            let _ = shared.native.set(id);
        }
        let (events_tx, events) = mpsc::channel(256);
        let reader = Reader {
            shared: Arc::clone(&shared),
            out: wire.out.downgrade(),
            events: events_tx,
            message: String::new(),
            blocks: HashMap::new(),
            tools: HashMap::new(),
        };
        tokio::spawn(reader.run(wire.inbound));
        Ok(Box::new(ClaudeSession {
            out: wire.out,
            events,
            shared,
            requests: 1,
            _tools: tools,
        }))
    }
}

fn base_args() -> Vec<String> {
    [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        // Permission prompts arrive on stdout as `can_use_tool` control requests.
        "--permission-prompt-tool",
        "stdio",
        // nit's runs do not pick up the user's or the repo's Claude settings.
        "--setting-sources",
        "",
        "--include-partial-messages",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// nit's tool server as Claude reads it, in a file only this account can read, removed with the
/// session. Its token opens the job's tools, and a command line is there for every account on
/// the machine to read (`ps`).
struct ToolsFile(PathBuf);

impl ToolsFile {
    fn write(server: &ToolServer) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let mcp = json!({"mcpServers": {"nit": {
            "type": "http",
            "url": server.url,
            "headers": {"Authorization": format!("Bearer {}", server.token)},
        }}});
        let path = std::env::temp_dir().join(format!(
            "nit-mcp-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // A name a nit that crashed left behind is removed and made anew, never opened as it is.
        let _ = std::fs::remove_file(&path);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?.write_all(mcp.to_string().as_bytes())?;
        Ok(Self(path))
    }
}

impl Drop for ToolsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn session_args(config: &SessionConfig, tools_file: Option<&Path>) -> Vec<String> {
    let mut args = base_args();
    let add = |args: &mut Vec<String>, flag: &str, value: &str| {
        args.extend([flag.to_owned(), value.to_owned()]);
    };
    let (tools, mode) = access_policy(config.access);
    add(&mut args, "--tools", tools);
    add(&mut args, "--permission-mode", mode);
    // Said no to up front, before nit is asked: the checkout's .git, nit's own commands for it,
    // and whatever nit keeps unreadable.
    let refused: Vec<String> = [
        "Read(./.git/**)",
        "Edit(./.git/**)",
        "Edit(./.nit/config.toml)",
        "Edit(./nit.toml)",
    ]
    .map(str::to_owned)
    .into_iter()
    .chain(
        config
            .unreadable
            .iter()
            .map(|path| format!("Read(./{path})")),
    )
    .collect();
    add(&mut args, "--disallowedTools", &refused.join(","));
    // The account's claude.ai connectors add their tool definitions to every turn, and the
    // user's auto-memory notes are about other work: neither belongs in nit's runs.
    add(
        &mut args,
        "--settings",
        r#"{"disableClaudeAiConnectors":true,"autoMemoryEnabled":false}"#,
    );
    if let Some((server, file)) = config.tools.as_ref().zip(tools_file) {
        add(&mut args, "--mcp-config", &file.to_string_lossy());
        // Only nit's server: not the user's, and not the repo's .mcp.json.
        args.push("--strict-mcp-config".to_owned());
        let allowed: Vec<_> = server
            .names
            .iter()
            .map(|name| format!("{NIT_TOOLS}{name}"))
            .collect();
        add(&mut args, "--allowedTools", &allowed.join(","));
    }
    if let Some(model) = &config.model {
        add(&mut args, "--model", model);
    }
    if let Some(effort) = config.effort {
        let effort = match effort {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        };
        add(&mut args, "--effort", effort);
    }
    if !config.instructions.is_empty() {
        add(&mut args, "--append-system-prompt", &config.instructions);
    }
    if let Some(schema) = &config.output {
        add(&mut args, "--json-schema", &schema.to_string());
    }
    if let Some(id) = &config.resume {
        args.push(format!("--resume={id}"));
    }
    args
}

/// nit's access as Claude's built-in tools and permission mode. Searching goes through nit's own
/// tools (its warm index), so Claude gets only Read, plus Edit and Write to edit. Read-only has
/// no tool that writes. Every write is asked through `can_use_tool`, inside `cwd` too: a text
/// rule can miss a path (`.GIT/hooks` on a file system that ignores case, a link), nit's check
/// follows it.
fn access_policy(access: Access) -> (&'static str, &'static str) {
    match access {
        Access::ReadOnly => ("Read", "default"),
        Access::Edit => ("Read,Edit,Write", "default"),
    }
}

/// Sends `initialize` and returns what Claude answers about itself.
async fn initialize(wire: &mut Wire) -> Result<Value, AgentError> {
    send(
        &wire.out,
        &control_request("nit-1", &json!({"subtype": "initialize", "hooks": null})),
    )?;
    let answer = async {
        loop {
            let line = wire.inbound.recv().await.ok_or(TransportError::Closed)??;
            // As in the reader: a line that is not JSON is the CLI talking to a human.
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["type"] != "control_response" {
                continue;
            }
            let response = &message["response"];
            return if response["subtype"] == "success" {
                Ok(response["response"].clone())
            } else {
                Err(AgentError::Protocol(
                    response["error"]
                        .as_str()
                        .unwrap_or("initialize failed")
                        .to_owned(),
                ))
            };
        }
    };
    tokio::time::timeout(HANDSHAKE, answer)
        .await
        .map_err(|_| AgentError::Protocol("claude did not answer initialize".into()))?
}

fn control_request(id: &str, request: &Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": request})
}

fn control_response(id: &str, response: &Value) -> Value {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}})
}

fn send(out: &mpsc::UnboundedSender<String>, message: &Value) -> Result<(), AgentError> {
    out.send(message.to_string())
        .map_err(|_| AgentError::Transport(TransportError::Closed))
}

/// What the session and its reader both need to know.
#[derive(Default)]
struct Shared {
    native: OnceLock<String>,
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
    interrupted: bool,
    /// Permission requests waiting for `respond`.
    pending: HashMap<RequestId, Pending>,
}

struct Pending {
    input: Value,
    suggestions: Value,
}

struct ClaudeSession {
    out: mpsc::UnboundedSender<String>,
    events: mpsc::Receiver<AgentEvent>,
    shared: Arc<Shared>,
    /// Control requests sent so far; `initialize` was the first.
    requests: u32,
    /// Kept while Claude runs: the file is removed when the session goes.
    _tools: Option<ToolsFile>,
}

#[async_trait]
impl AgentSession for ClaudeSession {
    async fn prompt(&mut self, turn: Turn) -> Result<(), AgentError> {
        let mut state = self.shared.turn();
        if state.running {
            return Err(AgentError::Busy);
        }
        send(
            &self.out,
            &json!({
                "type": "user",
                "message": {"role": "user", "content": turn.text},
                "parent_tool_use_id": null,
            }),
        )?;
        state.running = true;
        state.interrupted = false;
        Ok(())
    }

    fn events(&mut self) -> &mut mpsc::Receiver<AgentEvent> {
        &mut self.events
    }

    async fn respond(&mut self, request: RequestId, decision: Decision) -> Result<(), AgentError> {
        let Some(pending) = self.shared.turn().pending.remove(&request) else {
            return Err(AgentError::UnknownRequest(request));
        };
        let answer = match decision {
            Decision::Once => json!({"behavior": "allow", "updatedInput": pending.input}),
            // Claude proposes the rule that would stop it asking again; accepting it is "always".
            Decision::Always => {
                json!({"behavior": "allow", "updatedInput": pending.input, "updatedPermissions": pending.suggestions})
            }
            Decision::Reject => {
                json!({"behavior": "deny", "message": "Outside the working directory."})
            }
        };
        send(&self.out, &control_response(&request, &answer))
    }

    async fn interrupt(&mut self) -> Result<bool, AgentError> {
        let mut state = self.shared.turn();
        if !state.running {
            return Ok(false);
        }
        self.requests += 1;
        send(
            &self.out,
            &control_request(
                &format!("nit-{}", self.requests),
                &json!({"subtype": "interrupt"}),
            ),
        )?;
        state.interrupted = true;
        Ok(true)
    }

    fn native_id(&self) -> Option<&str> {
        self.shared.native.get().map(String::as_str)
    }
}

/// Turns Claude's stream into nit's events.
struct Reader {
    shared: Arc<Shared>,
    /// Weak, so the session dropping its sender is what stops the agent.
    out: mpsc::WeakUnboundedSender<String>,
    events: mpsc::Sender<AgentEvent>,
    /// The id of the assistant message being streamed.
    message: String,
    /// Text and thinking blocks of that message, by index.
    blocks: HashMap<u64, Block>,
    /// Tool calls waiting for their result.
    tools: HashMap<String, ItemKind>,
}

struct Block {
    id: String,
    thinking: bool,
    text: String,
}

impl Reader {
    async fn run(mut self, mut inbound: mpsc::UnboundedReceiver<Result<String, TransportError>>) {
        let lost = loop {
            // A line that is not JSON is the CLI talking to a human; nothing to act on.
            let message = match next_frame(&mut inbound).await {
                Ok(message) => message,
                Err(why) => break why,
            };
            for event in self.read(&message) {
                if self.events.send(event).await.is_err() {
                    return;
                }
            }
        };
        let was_running = {
            let mut state = self.shared.turn();
            state.pending.clear();
            std::mem::take(&mut state.running)
        };
        if was_running {
            // The session may already be gone; then nobody is waiting for this.
            let _ = self
                .events
                .send(AgentEvent::Done(Outcome::lost(lost)))
                .await;
        }
    }

    fn read(&mut self, message: &Value) -> Vec<AgentEvent> {
        match message["type"].as_str() {
            Some("system") if message["subtype"] == "init" => {
                if let Some(id) = message["session_id"].as_str() {
                    let _ = self.shared.native.set(id.to_owned());
                }
                Vec::new()
            }
            Some("stream_event") => self.stream(&message["event"]).into_iter().collect(),
            Some("assistant") => self.tool_calls(&message["message"]["content"]),
            Some("user") => self.tool_results(&message["message"]["content"]),
            Some("control_request") => self.asked(message).into_iter().collect(),
            Some("control_cancel_request") => {
                if let Some(id) = message["request_id"].as_str() {
                    self.shared.turn().pending.remove(id);
                }
                Vec::new()
            }
            Some("result") => self.result(message),
            _ => Vec::new(),
        }
    }

    /// Text arrives as stream events: a block opens, grows by deltas and closes.
    fn stream(&mut self, event: &Value) -> Option<AgentEvent> {
        let index = event["index"].as_u64();
        match event["type"].as_str()? {
            "message_start" => {
                event["message"]["id"]
                    .as_str()?
                    .clone_into(&mut self.message);
                self.blocks.clear();
                None
            }
            "content_block_start" => {
                let thinking = match event["content_block"]["type"].as_str()? {
                    "text" => false,
                    "thinking" => true,
                    _ => return None,
                };
                let block = Block {
                    id: format!("{}:{}", self.message, index?),
                    thinking,
                    text: String::new(),
                };
                let started = (!thinking).then(|| block.item(Status::Running));
                self.blocks.insert(index?, block);
                started
            }
            "content_block_delta" => {
                let block = self.blocks.get_mut(&index?)?;
                let delta = &event["delta"];
                let text = delta["text"]
                    .as_str()
                    .or_else(|| delta["thinking"].as_str())?;
                block.text.push_str(text);
                (!block.thinking).then(|| AgentEvent::Delta {
                    item: block.id.clone(),
                    text: text.to_owned(),
                })
            }
            "content_block_stop" => {
                let block = self.blocks.remove(&index?)?;
                // Thinking can arrive as a signature with no text; that is nothing to show.
                (!block.thinking || !block.text.is_empty()).then(|| block.item(Status::Done))
            }
            _ => None,
        }
    }

    /// A tool call is whole in the `assistant` snapshot, input included.
    fn tool_calls(&mut self, content: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        for block in content.as_array().into_iter().flatten() {
            let (Some("tool_use"), Some(id), Some(name)) = (
                block["type"].as_str(),
                block["id"].as_str(),
                block["name"].as_str(),
            ) else {
                continue;
            };
            if name == STRUCTURED_OUTPUT {
                continue;
            }
            let kind = tool_kind(name, &block["input"]);
            self.tools.insert(id.to_owned(), kind.clone());
            events.push(item(id, kind, Status::Running));
        }
        events
    }

    fn tool_results(&mut self, content: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        for block in content.as_array().into_iter().flatten() {
            let (Some("tool_result"), Some(id)) =
                (block["type"].as_str(), block["tool_use_id"].as_str())
            else {
                continue;
            };
            if let Some(kind) = self.tools.remove(id) {
                let status = if block["is_error"] == true {
                    Status::Failed
                } else {
                    Status::Done
                };
                events.push(item(id, kind, status));
            }
        }
        events
    }

    fn asked(&mut self, message: &Value) -> Option<AgentEvent> {
        let id = message["request_id"].as_str()?;
        let request = &message["request"];
        if request["subtype"] != "can_use_tool" {
            // nit registers no hooks and no in-process MCP server. Say so, or Claude waits.
            let refusal = json!({
                "type": "control_response",
                "response": {"subtype": "error", "request_id": id, "error": "nit does not handle this request"},
            });
            if let Some(out) = self.out.upgrade() {
                let _ = out.send(refusal.to_string());
            }
            return None;
        }
        let input = request["input"].clone();
        let action = request["tool_name"].as_str().unwrap_or_default().to_owned();
        let mut resources: Vec<String> = ["file_path", "notebook_path", "path"]
            .iter()
            .filter_map(|key| input[key].as_str().map(str::to_owned))
            .collect();
        // Glob's pattern and Grep's glob can name a directory too ("/etc/*", "../x/**"): the
        // part before the first wildcard is a path the search reads.
        let pattern = match action.as_str() {
            "Glob" => input["pattern"].as_str(),
            "Grep" => input["glob"].as_str(),
            _ => None,
        };
        if let Some(fixed) = pattern.and_then(|p| p.split(['*', '?', '[', '{']).next()) {
            if !fixed.is_empty() {
                resources.push(fixed.to_owned());
            }
        }
        let suggestions = request["permission_suggestions"].clone();
        self.shared
            .turn()
            .pending
            .insert(id.to_owned(), Pending { input, suggestions });
        Some(AgentEvent::Request(Request {
            id: id.to_owned(),
            action,
            resources,
        }))
    }

    fn result(&mut self, message: &Value) -> Vec<AgentEvent> {
        let interrupted = {
            let mut state = self.shared.turn();
            state.running = false;
            state.pending.clear();
            std::mem::take(&mut state.interrupted)
        };
        let failed = message["is_error"] == true || message["subtype"] != "success";
        // An interrupt that came too late leaves the turn finished, answer and all.
        let status = match (failed, interrupted) {
            (false, _) => Status::Done,
            (true, true) => Status::Stopped,
            (true, false) => Status::Failed,
        };
        // A tool the turn left without a result did not finish.
        let unfinished = if status == Status::Done {
            Status::Failed
        } else {
            status
        };
        let mut events: Vec<_> = self
            .tools
            .drain()
            .map(|(id, kind)| item(&id, kind, unfinished))
            .collect();
        self.blocks.clear();

        let usage = &message["usage"];
        let tokens = |key: &str| usage[key].as_u64().unwrap_or(0);
        events.push(AgentEvent::Usage(Usage {
            input_tokens: tokens("input_tokens")
                + tokens("cache_creation_input_tokens")
                + tokens("cache_read_input_tokens"),
            output_tokens: tokens("output_tokens"),
            cache_read_tokens: tokens("cache_read_input_tokens"),
            cache_write_tokens: tokens("cache_creation_input_tokens"),
        }));
        let structured = Some(message["structured_output"].clone()).filter(|v| !v.is_null());
        events.push(AgentEvent::Done(Outcome {
            status,
            failure: (status == Status::Failed).then(|| failure(message)),
            structured: structured.filter(|_| status == Status::Done),
            reusable: true,
            cost_usd: message["total_cost_usd"].as_f64(),
        }));
        events
    }
}

impl Block {
    fn item(&self, status: Status) -> AgentEvent {
        let kind = if self.thinking {
            ItemKind::Reasoning(self.text.clone())
        } else {
            ItemKind::Text(self.text.clone())
        };
        item(&self.id, kind, status)
    }
}

fn item(id: &str, kind: ItemKind, status: Status) -> AgentEvent {
    AgentEvent::Item(Item {
        id: id.to_owned(),
        kind,
        status,
    })
}

fn tool_kind(name: &str, input: &Value) -> ItemKind {
    match name {
        "Edit" | "Write" | "NotebookEdit" => ItemKind::Edit {
            path: target_of(input),
        },
        // nit's own tools by their own names, as every agent reports them.
        _ => ItemKind::Tool {
            name: name.strip_prefix(NIT_TOOLS).unwrap_or(name).to_owned(),
            target: target_of(input),
        },
    }
}

/// Why a turn failed, from Claude's `result` message.
fn failure(result: &Value) -> Failure {
    let message = result["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|joined| !joined.is_empty())
        .or_else(|| result["result"].as_str().map(str::to_owned))
        .or_else(|| result["subtype"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let http = result["api_error_status"].as_u64();
    let class = match http {
        Some(401 | 403) => FailureClass::Auth,
        Some(429) => FailureClass::UsageLimit,
        Some(_) => FailureClass::Provider,
        None if result["subtype"] == "error_max_structured_output_retries" => FailureClass::Invalid,
        None => FailureClass::Unknown,
    };
    Failure::new(class, message)
}
