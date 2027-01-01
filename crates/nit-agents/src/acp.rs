//! Any agent that speaks the Agent Client Protocol (agentclientprotocol.com): JSON-RPC over the
//! agent's stdin and stdout, one process per session. nit is the client. It offers the agent
//! no file system and no terminal of its own: the agent works in the session's folder with its
//! own tools and asks before it acts. Only protocol version 1 is spoken here.

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::agent::{
    target_of, Access, AgentDriver, AgentError, AgentEvent, AgentSession, Auth, Decision,
    FailureClass, Item, ItemKind, Outcome, Probe, Request, RequestId, SessionConfig, Status, Turn,
};
use crate::rpc::{
    lock, next_frame, refused, Frames, Rpc, Waiting, WeakRpc, AUTH_REQUIRED, NO_METHOD,
};
use crate::transport::{wire, ChildTransport, Launch, Spawner, TransportError};

pub struct AcpDriver {
    id: &'static str,
    name: &'static str,
    /// The agent's command: `opencode acp`, `agy acp`.
    program: String,
    args: Vec<String>,
    spawn: Spawner,
    /// What to set on each session, by the choice's category: (`model`, `gpt-5`).
    wanted: Vec<(String, String)>,
    /// What nit's tools server is called in the agent's list of them.
    server: String,
}

/// The name nit's tools server goes by, new each time nit starts. A checkout can hold the config
/// of MCP servers of its own, which some agents load: one called `nit` there must not pass for
/// nit's, whose tools run without asking ([`OwnTools`]).
static SERVER: LazyLock<String> =
    LazyLock::new(|| format!("nit_{:016x}", RandomState::new().hash_one("nit")));

/// How many times one turn is asked to go on after a refusal ended it.
const GOES_ON: u32 = 5;

/// The category of the choice that is the agent's model, in ACP's words.
pub const MODEL: &str = "model";
/// The category of the choice that is how hard the agent thinks.
pub const THOUGHT: &str = "thought_level";

/// Something an agent lets a session choose between (ACP's session config options): its
/// model, how hard it thinks. Only lists are read; a switch nit never shows is left as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "testing", derive(ts_rs::TS), ts(rename = "AgentChoice"))]
pub struct Choice {
    /// The agent's id for it, which setting it names.
    pub id: String,
    pub name: String,
    /// What kind of choice it is, when the agent says: [`MODEL`], [`THOUGHT`].
    pub category: Option<String>,
    /// The value in use until another is set.
    pub current: String,
    /// What can be chosen, in the agent's order.
    pub values: Vec<ChoiceValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    feature = "testing",
    derive(ts_rs::TS),
    ts(rename = "AgentChoiceValue")
)]
pub struct ChoiceValue {
    pub value: String,
    pub name: String,
}

/// The choices in the answer to `session/new` or `session/load`.
fn choices_of(result: &Value) -> Vec<Choice> {
    let text = |v: &Value, key: &str| v[key].as_str().map(str::to_owned);
    let listed = result["configOptions"].as_array();
    let choices = listed.into_iter().flatten().filter_map(|option| {
        if option["type"] != "select" {
            return None;
        }
        let values = option["options"]
            .as_array()
            .into_iter()
            .flatten()
            // A group holds its values under a heading: nit lists them flat, in order.
            .flat_map(|v| match v["options"].as_array() {
                Some(grouped) => grouped.iter().collect(),
                None => vec![v],
            })
            .filter_map(|v| {
                Some(ChoiceValue {
                    value: text(v, "value")?,
                    name: text(v, "name")?,
                })
            })
            .collect();
        Some(Choice {
            id: text(option, "id")?,
            name: text(option, "name")?,
            category: text(option, "category"),
            current: text(option, "currentValue")?,
            values,
        })
    });
    choices.collect()
}

impl AcpDriver {
    #[must_use]
    pub fn new(id: &'static str, name: &'static str, command: &[String]) -> Self {
        Self {
            server: SERVER.clone(),
            ..Self::with_spawner(id, name, command, ChildTransport::spawner())
        }
    }

    /// A driver whose agent is whatever `spawn` returns: a recorded transcript, in tests.
    #[must_use]
    pub fn with_spawner(
        id: &'static str,
        name: &'static str,
        command: &[String],
        spawn: Spawner,
    ) -> Self {
        Self {
            id,
            name,
            program: command.first().cloned().unwrap_or_default(),
            args: command.get(1..).unwrap_or_default().to_vec(),
            spawn,
            wanted: Vec::new(),
            server: "nit".into(),
        }
    }

    /// Sets these on every session it opens, each by its choice's category and value:
    /// (`model`, `gpt-5`). An agent that offers no choice of that category keeps its own.
    #[must_use]
    pub fn with_choices(mut self, wanted: Vec<(String, String)>) -> Self {
        self.wanted = wanted;
        self
    }

    /// What this agent lets a session choose between, read from a session opened in `cwd` and
    /// closed again with nothing asked of it.
    ///
    /// # Errors
    /// When the agent can't be started or signed in, or opens no session.
    pub async fn choices(&self, cwd: &std::path::Path) -> Result<Vec<Choice>, AgentError> {
        let agent = self.connect(Some(cwd)).await?;
        let made = agent
            .session("session/new", json!({"cwd": cwd, "mcpServers": []}))
            .await?;
        Ok(choices_of(&made))
    }

    /// Sets what was asked for ([`Self::with_choices`]) on a session, where it differs from
    /// what the agent already uses.
    async fn choose(
        &self,
        agent: &Connection,
        session: &str,
        offered: &[Choice],
    ) -> Result<(), AgentError> {
        for (category, value) in &self.wanted {
            let of_category = |c: &&Choice| c.category.as_deref() == Some(category.as_str());
            let Some(choice) = offered.iter().find(of_category) else {
                continue;
            };
            if choice.current == *value {
                continue;
            }
            // Asked for by name in Settings: a value the agent no longer has is said, not skipped.
            if !choice.values.iter().any(|v| v.value == *value) {
                return Err(AgentError::Refused(format!(
                    "The agent has no {} called {value}: choose again in Settings → AI",
                    choice.name.to_lowercase()
                )));
            }
            let set = json!({"sessionId": session, "configId": choice.id, "value": value});
            agent
                .rpc
                .ask("session/set_config_option", &set)
                .await?
                .map_err(|error| refused("session/set_config_option", &error))?;
        }
        Ok(())
    }

    async fn connect(&self, cwd: Option<&std::path::Path>) -> Result<Connection, AgentError> {
        let launch = Launch {
            program: self.program.clone(),
            args: self.args.clone(),
            cwd: cwd.map(std::path::Path::to_path_buf),
            env: crate::transport::provider_env(),
        };
        Connection::start((self.spawn)(&launch)?).await
    }
}

#[async_trait]
impl AgentDriver for AcpDriver {
    fn id(&self) -> &'static str {
        self.id
    }

    fn name(&self) -> &'static str {
        self.name
    }

    async fn probe(&self) -> Probe {
        match self.connect(None).await {
            Ok(agent) => Probe {
                installed: true,
                version: agent.hello["agentInfo"]["version"]
                    .as_str()
                    .map(str::to_owned),
                // An ACP agent says whether it is signed in only when a session is asked for.
                auth: Auth::Unknown,
                models: Vec::new(),
                note: None,
            },
            Err(AgentError::Transport(e @ TransportError::NotInstalled { .. })) => {
                Probe::missing(e.to_string())
            }
            Err(e) => Probe::unknown(e.to_string()),
        }
    }

    async fn open(&self, config: SessionConfig) -> Result<Box<dyn AgentSession>, AgentError> {
        let agent = self.connect(Some(&config.cwd)).await?;
        let capabilities = &agent.hello["agentCapabilities"];
        // nit's tools are reached over HTTP; an agent that can't is left with its own.
        let servers = match &config.tools {
            Some(tools) if capabilities["mcpCapabilities"]["http"] == true => json!([{
                "type": "http",
                "name": self.server,
                "url": tools.url,
                "headers": [{"name": "Authorization", "value": format!("Bearer {}", tools.token)}],
            }]),
            _ => json!([]),
        };
        let mut params = json!({"cwd": config.cwd, "mcpServers": servers});
        let resumed = config
            .resume
            .as_ref()
            .filter(|_| capabilities["loadSession"] == true);
        let (session, opened) = if let Some(id) = resumed {
            params["sessionId"] = json!(id);
            // The agent replays the conversation as updates while it loads: nit has it already.
            (id.clone(), agent.session("session/load", params).await?)
        } else {
            let made = agent.session("session/new", params).await?;
            let id = made["sessionId"]
                .as_str()
                .ok_or_else(|| AgentError::Protocol("session/new returned no session id".into()))?
                .to_owned();
            (id, made)
        };
        let offered = choices_of(&opened);
        self.choose(&agent, &session, &offered).await?;
        let read_only = config.access == Access::ReadOnly;
        // In the agent's own read-only mode it never tries; without one, a turn that runs a
        // change without asking fails. One it asks about is refused, and the turn goes on.
        let watch = read_only && !read_only_mode(&agent, &session, &opened, &offered).await?;
        let (events_tx, events) = mpsc::channel(256);
        let reader = Reader {
            state: Arc::clone(&agent.state),
            rpc: agent.rpc.weak(),
            session: session.clone(),
            own: config.tools.as_ref().map(|tools| OwnTools {
                server: self.server.clone(),
                names: tools.names.clone(),
            }),
            events: events_tx,
            read_only,
            watch,
            tried: None,
            changing: HashMap::new(),
            structured: config.output.is_some(),
            message: None,
            tools: HashMap::new(),
            last_text: String::new(),
            cost_usd: None,
            went_on: 0,
        };
        let frames = agent.take_frames();
        tokio::spawn(reader.run(frames));
        Ok(Box::new(AcpSession {
            agent,
            session,
            // A resumed conversation has its instructions already.
            first: resumed.is_none(),
            config,
            events,
        }))
    }
}

#[derive(Default)]
struct State {
    /// The id of the running turn's `session/prompt`: its answer ends the turn.
    turn: Option<u64>,
    /// Permission requests waiting for `respond`.
    pending: HashMap<RequestId, Pending>,
    /// What nit refused last, until the agent says something after it: some agents (Antigravity)
    /// end their turn at a refusal, with no answer.
    refused: Option<String>,
}

/// A permission request the agent waits on: the JSON-RPC id to answer, the options to answer
/// with, and what it asked to do.
struct Pending {
    id: Value,
    options: Value,
    what: String,
}

/// nit's own tools, as the agent names them when it asks to call one.
struct OwnTools {
    server: String,
    names: Vec<String>,
}

impl OwnTools {
    /// Whether this is a call to one of them. ACP has no field for the server a tool is from:
    /// this is how Antigravity says it. The other agents call them without asking.
    fn called_by(&self, call: &Value) -> bool {
        let input = &call["rawInput"];
        call["name"] == "call_mcp_tool"
            && input["ServerName"] == self.server.as_str()
            && self
                .names
                .iter()
                .any(|name| input["ToolName"] == name.as_str())
    }
}

/// One running agent, after `initialize`.
struct Connection {
    rpc: Rpc,
    state: Arc<Mutex<State>>,
    /// What isn't an answer to a call, until a session's reader takes it.
    frames: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
    hello: Value,
}

impl Connection {
    async fn start(transport: Box<dyn crate::transport::Transport>) -> Result<Self, AgentError> {
        let wire = wire(transport);
        let state: Arc<Mutex<State>> = Arc::default();
        let (frames_tx, frames) = mpsc::unbounded_channel();
        let rpc = Rpc::new(wire.out, Frames::ACP, "the agent");
        tokio::spawn(route(
            wire.inbound,
            rpc.waiting(),
            Arc::clone(&state),
            frames_tx,
        ));
        let mut agent = Self {
            rpc,
            state,
            frames: Mutex::new(Some(frames)),
            hello: Value::Null,
        };
        agent.hello = agent
            .rpc
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                    "clientInfo": {"name": "nit", "title": "nit", "version": env!("CARGO_PKG_VERSION")},
                }),
            )
            .await?;
        Ok(agent)
    }

    fn take_frames(&self) -> mpsc::UnboundedReceiver<Value> {
        let taken = self
            .frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // Taken once, by the one session a connection serves.
        taken.unwrap_or_else(|| mpsc::unbounded_channel().1)
    }

    /// `session/new` or `session/load`. An agent that wants a sign-in first is signed in with
    /// the first way it offers that needs no terminal (its saved login, usually), once.
    async fn session(&self, method: &str, params: Value) -> Result<Value, AgentError> {
        match self.rpc.ask(method, &params).await? {
            Err(error) if error["code"] == AUTH_REQUIRED => {}
            answered => return answered.map_err(|error| refused(method, &error)),
        }
        // In the agent's own words: it knows why (no saved login, an account it won't take).
        let signed_out = |error: &Value| {
            let why = error["message"].as_str().unwrap_or("it gave no reason");
            AgentError::Refused(format!("The agent couldn't sign in: {why}"))
        };
        let ways = self.hello["authMethods"].as_array();
        let Some(way) = ways
            .into_iter()
            .flatten()
            .find(|way| way["type"] != "terminal")
            .and_then(|way| way["id"].as_str())
        else {
            return Err(AgentError::Refused(
                "The agent isn't signed in: sign in with its own command, then try again".into(),
            ));
        };
        self.rpc
            .ask("authenticate", &json!({"methodId": way}))
            .await?
            .map_err(|error| signed_out(&error))?;
        self.rpc
            .ask(method, &params)
            .await?
            .map_err(|error| signed_out(&error))
    }
}

/// Answers go to the call waiting for them; everything else, and the answer that ends a turn,
/// goes to the session's reader. When the agent goes away the reader hears it once.
async fn route(
    mut inbound: mpsc::UnboundedReceiver<Result<String, TransportError>>,
    calls: Waiting,
    state: Arc<Mutex<State>>,
    frames: mpsc::UnboundedSender<Value>,
) {
    let lost = loop {
        let frame = match next_frame(&mut inbound).await {
            Ok(frame) => frame,
            Err(lost) => break lost,
        };
        if frame.get("method").is_some() {
            // Decided as it arrives: what a conversation replays while it loads, before any
            // turn, is history nit has already.
            let replayed = frame["method"] == "session/update" && lock(&state).turn.is_none();
            if !replayed {
                let _ = frames.send(frame);
            }
            continue;
        }
        let id = frame["id"].as_u64();
        if !calls.settle(&frame) && id.is_some() && id == lock(&state).turn {
            let _ = frames.send(json!({"method": "nit/turn", "params": frame}));
        }
    };
    calls.close();
    let _ = frames.send(json!({"method": "nit/lost", "params": {"message": lost}}));
}

struct AcpSession {
    agent: Connection,
    session: String,
    first: bool,
    config: SessionConfig,
    events: mpsc::Receiver<AgentEvent>,
}

#[async_trait]
impl AgentSession for AcpSession {
    async fn prompt(&mut self, turn: Turn) -> Result<(), AgentError> {
        if lock(&self.agent.state).turn.is_some() {
            return Err(AgentError::Busy);
        }
        let mut text = turn.text;
        if std::mem::take(&mut self.first) {
            // ACP has no place for instructions every agent honours: they lead the first turn.
            let mut lead = self.config.instructions.clone();
            if let Some(schema) = &self.config.output {
                lead.push_str("\n\nAnswer with one JSON value that matches this JSON Schema, and nothing else:\n");
                lead.push_str(&schema.to_string());
            }
            if !lead.trim().is_empty() {
                text = format!("{lead}\n\n{text}");
            }
        }
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        // Held across the send, so the answer can't arrive before its id is known.
        let mut state = lock(&self.agent.state);
        state.refused = None;
        state.turn = Some(self.agent.rpc.request("session/prompt", &params, None)?);
        Ok(())
    }

    fn events(&mut self) -> &mut mpsc::Receiver<AgentEvent> {
        &mut self.events
    }

    async fn respond(&mut self, request: RequestId, decision: Decision) -> Result<(), AgentError> {
        let asked = {
            let mut state = lock(&self.agent.state);
            let Some(asked) = state.pending.remove(&request) else {
                return Err(AgentError::UnknownRequest(request));
            };
            if decision == Decision::Reject {
                state.refused = Some(asked.what.clone());
            }
            asked
        };
        self.agent
            .rpc
            .send(&answer_permission(&asked.id, &asked.options, decision))
    }

    async fn interrupt(&mut self) -> Result<bool, AgentError> {
        let (running, waiting) = {
            let mut state = lock(&self.agent.state);
            // A turn being stopped isn't asked to go on.
            state.refused = None;
            (state.turn.is_some(), std::mem::take(&mut state.pending))
        };
        if !running {
            return Ok(false);
        }
        // A cancelled turn's open questions are answered as cancelled, as ACP asks.
        for Pending { id, .. } in waiting.into_values() {
            let cancelled = json!({"outcome": {"outcome": "cancelled"}});
            self.agent.rpc.send(&Frames::ACP.answer(&id, cancelled))?;
        }
        let cancel = json!({"sessionId": self.session});
        self.agent
            .rpc
            .send(&Frames::ACP.notify("session/cancel", cancel))?;
        Ok(true)
    }

    fn native_id(&self) -> Option<&str> {
        Some(&self.session)
    }
}

/// The answer to a permission request: the agent's own option of the kind the decision means.
fn answer_permission(id: &Value, options: &Value, decision: Decision) -> Value {
    let wanted: &[&str] = match decision {
        Decision::Once => &["allow_once", "allow_always"],
        Decision::Always => &["allow_always", "allow_once"],
        Decision::Reject => &["reject_once", "reject_always"],
    };
    let option = wanted.iter().find_map(|kind| {
        let options = options.as_array()?;
        options.iter().find(|o| o["kind"] == *kind)?["optionId"].as_str()
    });
    let outcome = match option {
        Some(option) => json!({"outcome": "selected", "optionId": option}),
        // Nothing the agent offered means this: the action doesn't happen.
        None => json!({"outcome": "cancelled"}),
    };
    Frames::ACP.answer(id, json!({"outcome": outcome}))
}

/// Turns the agent's frames into nit's events.
struct Reader {
    state: Arc<Mutex<State>>,
    /// Weak, so the session dropping its connection is what stops the agent.
    rpc: WeakRpc,
    session: String,
    own: Option<OwnTools>,
    events: mpsc::Sender<AgentEvent>,
    read_only: bool,
    /// Whether a read-only turn must be stopped as soon as the agent runs a change.
    watch: bool,
    /// The change a read-only turn ran without asking, which fails it.
    tried: Option<String>,
    /// The turn's tool calls that change the checkout or run a command, their titles by id:
    /// ACP tells a call's kind once, and that it runs in a later update.
    changing: HashMap<String, String>,
    structured: bool,
    /// The message being streamed: its item id, whether it is a thought, and its text so far.
    message: Option<(String, bool, String)>,
    /// Tool calls seen, by id: ACP sends only what changed.
    tools: HashMap<String, Item>,
    /// The turn's last message: the answer, when a structured one was asked for.
    last_text: String,
    cost_usd: Option<f64>,
    /// How many times this turn was asked to go on after a refusal ended it.
    went_on: u32,
}

impl Reader {
    async fn run(mut self, mut frames: mpsc::UnboundedReceiver<Value>) {
        let mut messages = 0_u64;
        while let Some(frame) = frames.recv().await {
            let params = &frame["params"];
            let events = match frame["method"].as_str().unwrap_or_default() {
                "session/update" => self.update(&params["update"], &mut messages),
                "session/request_permission" => self.permission(&frame["id"], params),
                "nit/turn" => self.done(params),
                "nit/lost" => self.lost(params["message"].as_str().unwrap_or("closed")),
                _ => {
                    // nit offers no file system and no terminal: a request for one is refused.
                    if !frame["id"].is_null() {
                        self.rpc.send(&Frames::ACP.refuse(
                            &frame["id"],
                            NO_METHOD,
                            "nit doesn't offer this",
                        ));
                    }
                    Vec::new()
                }
            };
            for event in events {
                if self.events.send(event).await.is_err() {
                    return;
                }
            }
        }
    }

    /// The streamed message as a finished item, if one was being streamed.
    fn close_message(&mut self) -> Option<AgentEvent> {
        let (id, thought, text) = self.message.take()?;
        if !thought {
            self.last_text.clone_from(&text);
        }
        let kind = if thought {
            ItemKind::Reasoning(text)
        } else {
            ItemKind::Text(text)
        };
        Some(AgentEvent::Item(Item {
            id,
            kind,
            status: Status::Done,
        }))
    }

    fn update(&mut self, update: &Value, messages: &mut u64) -> Vec<AgentEvent> {
        // What arrived after the turn's answer, read once its end is told, belongs to no turn.
        if lock(&self.state).turn.is_none() {
            return Vec::new();
        }
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            kind @ ("agent_message_chunk" | "agent_thought_chunk") => {
                let Some(text) = update["content"]["text"].as_str() else {
                    return Vec::new();
                };
                let thought = kind == "agent_thought_chunk";
                if !thought && !text.trim().is_empty() {
                    lock(&self.state).refused = None;
                }
                let mut events = Vec::new();
                if self.message.as_ref().is_some_and(|(_, t, _)| *t != thought) {
                    events.extend(self.close_message());
                }
                let (id, _, so_far) = self.message.get_or_insert_with(|| {
                    *messages += 1;
                    (format!("message-{messages}"), thought, String::new())
                });
                so_far.push_str(text);
                events.push(AgentEvent::Delta {
                    item: id.clone(),
                    text: text.to_owned(),
                });
                events
            }
            "tool_call" | "tool_call_update" => {
                self.stop_a_change(update);
                let mut events: Vec<_> = self.close_message().into_iter().collect();
                events.extend(self.tool(update).map(AgentEvent::Item));
                events
            }
            "usage_update" if update["cost"]["currency"] == "USD" => {
                self.cost_usd = update["cost"]["amount"].as_f64();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Cancels the turn the first time a read-only session's agent runs a change. Only one it
    /// didn't ask about can run: nit refuses every change asked of it in a read-only session
    /// ([`Self::permission`]), and a change proposed and refused leaves the turn going.
    fn stop_a_change(&mut self, update: &Value) {
        if !self.watch || self.is_own(update) {
            return;
        }
        let Some(id) = update["toolCallId"].as_str() else {
            return;
        };
        if changes(update) {
            let what = update["title"].as_str().unwrap_or("a change");
            self.changing.insert(id.to_owned(), what.to_owned());
        }
        let runs = matches!(update["status"].as_str(), Some("in_progress" | "completed"));
        if self.tried.is_some() || !runs {
            return;
        }
        let Some(what) = self.changing.get(id) else {
            return;
        };
        self.tried = Some(what.clone());
        let cancel = Frames::ACP.notify("session/cancel", json!({"sessionId": self.session}));
        self.rpc.send(&cancel);
    }

    /// Whether a tool call is to one of nit's own tools.
    fn is_own(&self, call: &Value) -> bool {
        self.own.as_ref().is_some_and(|own| own.called_by(call))
    }

    /// A tool call as it stands after this update.
    fn tool(&mut self, update: &Value) -> Option<Item> {
        let id = update["toolCallId"].as_str()?;
        let status = match update["status"].as_str() {
            Some("completed") => Some(Status::Done),
            Some("failed") => Some(Status::Failed),
            Some(_) => Some(Status::Running),
            None => None,
        };
        let path = update["locations"][0]["path"].as_str();
        let kind = match (update["kind"].as_str(), path, update["title"].as_str()) {
            (Some("edit" | "delete" | "move"), Some(path), _) => Some(ItemKind::Edit {
                path: path.to_owned(),
            }),
            (_, _, Some(title)) => Some(ItemKind::Tool {
                name: title.to_owned(),
                target: path.map_or_else(|| target_of(&update["rawInput"]), str::to_owned),
            }),
            _ => None,
        };
        let item = self.tools.entry(id.to_owned()).or_insert_with(|| Item {
            id: id.to_owned(),
            kind: ItemKind::Tool {
                name: "tool".into(),
                target: String::new(),
            },
            status: Status::Running,
        });
        if let Some(kind) = kind {
            item.kind = kind;
        }
        if let Some(status) = status {
            item.status = status;
        }
        Some(item.clone())
    }

    fn permission(&mut self, id: &Value, params: &Value) -> Vec<AgentEvent> {
        let call = &params["toolCall"];
        // The agent was given them to use, and they only read what the job may.
        if self.is_own(call) {
            self.rpc
                .send(&answer_permission(id, &params["options"], Decision::Once));
            return Vec::new();
        }
        let what = call["title"].as_str().unwrap_or("act").to_owned();
        let resources: Vec<String> = call["locations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["path"].as_str().map(str::to_owned))
            .collect();
        // A read-only session never changes the checkout, whatever the agent asks. What it may
        // read is the job's to decide (`nit-ai`'s `confine`).
        if self.read_only && changes(call) {
            if let Some(each) = call["toolCallId"].as_str() {
                self.changing.insert(each.to_owned(), what.clone());
            }
            lock(&self.state).refused = Some(what);
            self.rpc
                .send(&answer_permission(id, &params["options"], Decision::Reject));
            return Vec::new();
        }
        let request = call["toolCallId"]
            .as_str()
            .map_or_else(|| id.to_string(), str::to_owned);
        let asked = Pending {
            id: id.clone(),
            options: params["options"].clone(),
            what: what.clone(),
        };
        lock(&self.state).pending.insert(request.clone(), asked);
        vec![AgentEvent::Request(Request {
            id: request,
            action: what,
            resources,
        })]
    }

    /// Asks an agent that ended its turn at a refusal, with no answer, to go on without what was
    /// refused; whether it did. nit's turn is then still running.
    fn go_on(&mut self, answer: &Value) -> bool {
        let ended = answer["result"]["stopReason"] == "end_turn" && self.tried.is_none();
        let answered = self.structured && json_in(&self.last_text).is_some();
        if !ended || answered || self.went_on == GOES_ON {
            return false;
        }
        // Held across the send, so a stop comes before this and prevents it, or after and
        // cancels the new request, and the answer can't arrive before its id is known.
        let mut state = lock(&self.state);
        let Some(what) = &state.refused else {
            return false;
        };
        let text = format!("nit refused this, and will refuse it again: {what}. Go on without it, with nit's tools and the files in this folder, and finish what you were asked, in the form it was asked for.");
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        let Some(id) = self.rpc.request("session/prompt", params) else {
            return false;
        };
        state.turn = Some(id);
        state.refused = None;
        state.pending.clear();
        self.went_on += 1;
        true
    }

    /// The turn's end: the answer to its `session/prompt`.
    fn done(&mut self, answer: &Value) -> Vec<AgentEvent> {
        let mut events: Vec<_> = self.close_message().into_iter().collect();
        if self.go_on(answer) {
            return events;
        }
        self.went_on = 0;
        let refused = {
            let mut state = lock(&self.state);
            state.turn = None;
            state.pending.clear();
            state.refused.take()
        };
        self.changing.clear();
        let failed = |class, message: String| Outcome {
            cost_usd: self.cost_usd,
            ..Outcome::failed(class, message)
        };
        let outcome = if let Some(tried) = self.tried.take() {
            failed(
                FailureClass::Permission,
                format!("The agent ran this without asking first, in work that only reads, so nit stopped it: {tried}. Set the agent to ask before it runs commands or edits files, then try again."),
            )
        } else if let Some(error) = answer.get("error") {
            let message = error["message"].as_str().unwrap_or("the turn failed");
            let class = if error["code"] == AUTH_REQUIRED {
                FailureClass::Auth
            } else {
                FailureClass::Provider
            };
            failed(class, message.to_owned())
        } else {
            match answer["result"]["stopReason"].as_str() {
                Some("cancelled") => Outcome {
                    status: Status::Stopped,
                    failure: None,
                    structured: None,
                    reusable: true,
                    cost_usd: self.cost_usd,
                },
                Some("end_turn") | None => {
                    let structured = self.structured.then(|| json_in(&self.last_text));
                    match structured {
                        Some(None) if refused.is_some() => failed(
                            FailureClass::Permission,
                            format!(
                                "the agent stopped without an answer each time nit refused what it asked to do, last: {}",
                                refused.unwrap_or_default()
                            ),
                        ),
                        Some(None) => failed(
                            FailureClass::Invalid,
                            "the agent's answer wasn't the JSON nit asked for".into(),
                        ),
                        structured => Outcome {
                            status: Status::Done,
                            failure: None,
                            structured: structured.flatten(),
                            reusable: true,
                            cost_usd: self.cost_usd,
                        },
                    }
                }
                Some(reason) => failed(
                    FailureClass::Provider,
                    format!("the agent stopped early: {reason}"),
                ),
            }
        };
        self.last_text.clear();
        self.cost_usd = None;
        events.push(AgentEvent::Done(outcome));
        events
    }

    fn lost(&mut self, why: &str) -> Vec<AgentEvent> {
        self.tried = None;
        self.changing.clear();
        self.went_on = 0;
        if lock(&self.state).turn.take().is_none() {
            return Vec::new();
        }
        vec![AgentEvent::Done(Outcome::lost(why))]
    }
}

/// Whether a tool call changes the checkout or runs a command, by the kind the agent gives it.
fn changes(call: &Value) -> bool {
    matches!(
        call["kind"].as_str(),
        Some("edit" | "delete" | "move" | "execute")
    )
}

/// Puts a read-only session in the agent's own mode for that (`plan`, `read-only`) when it offers
/// one, as a config option of the mode category or a session mode; true when the session is in it.
async fn read_only_mode(
    agent: &Connection,
    session: &str,
    opened: &Value,
    offered: &[Choice],
) -> Result<bool, AgentError> {
    let reads_only = |id: &str, name: &str| {
        ["plan", "read-only", "readonly", "read only"]
            .iter()
            .any(|m| id.eq_ignore_ascii_case(m) || name.eq_ignore_ascii_case(m))
    };
    let option = offered
        .iter()
        .filter(|c| c.category.as_deref() == Some("mode"))
        .find_map(|c| Some((c, c.values.iter().find(|v| reads_only(&v.value, &v.name))?)));
    if let Some((choice, value)) = option {
        if choice.current == value.value {
            return Ok(true);
        }
        let set = json!({"sessionId": session, "configId": choice.id, "value": value.value});
        return Ok(agent
            .rpc
            .ask("session/set_config_option", &set)
            .await?
            .is_ok());
    }
    let modes = &opened["modes"];
    let mode = modes["availableModes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| {
            let text = |key: &str| m[key].as_str().unwrap_or_default();
            reads_only(text("id"), text("name"))
        });
    let Some(id) = mode.and_then(|m| m["id"].as_str()) else {
        return Ok(false);
    };
    if modes["currentModeId"] == id {
        return Ok(true);
    }
    let set = json!({"sessionId": session, "modeId": id});
    Ok(agent.rpc.ask("session/set_mode", &set).await?.is_ok())
}

/// The JSON value in an answer: the whole text, or what a code fence or the outermost braces
/// hold when the agent wrapped it.
fn json_in(text: &str) -> Option<Value> {
    let text = text.trim();
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let (start, end) = (text.find(['{', '['])?, text.rfind(['}', ']'])?);
    serde_json::from_str(text.get(start..=end)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_as_json_with_or_without_a_wrapper() {
        assert_eq!(json_in(r#"{"a": 1}"#), Some(json!({"a": 1})));
        assert_eq!(
            json_in("```json\n{\"a\": [1, 2]}\n```"),
            Some(json!({"a": [1, 2]}))
        );
        assert_eq!(json_in("Here it is: [1, 2]. Done"), Some(json!([1, 2])));
        assert_eq!(json_in("no json here"), None);
    }

    #[test]
    fn a_decision_picks_the_agents_own_option() {
        let options = json!([
            {"optionId": "yes", "kind": "allow_once"},
            {"optionId": "no", "kind": "reject_once"},
        ]);
        let chosen = |decision| {
            answer_permission(&json!(7), &options, decision)["result"]["outcome"].clone()
        };
        assert_eq!(
            chosen(Decision::Once),
            json!({"outcome": "selected", "optionId": "yes"})
        );
        // No "always" on offer: once is the nearest yes.
        assert_eq!(
            chosen(Decision::Always),
            json!({"outcome": "selected", "optionId": "yes"})
        );
        assert_eq!(
            chosen(Decision::Reject),
            json!({"outcome": "selected", "optionId": "no"})
        );
        let none = answer_permission(&json!(7), &json!([]), Decision::Once);
        assert_eq!(none["result"]["outcome"], json!({"outcome": "cancelled"}));
    }
}
