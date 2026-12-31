//! The agent seam: a cheap [`AgentDriver`] that probes and opens, and an [`AgentSession`] that
//! runs turns. The shape is ACP's: session, prompt, update stream, permission request, cancel.

use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::transport::TransportError;

/// Cheap and stateless: what `nit status` and Settings ask.
#[async_trait]
pub trait AgentDriver: Send + Sync {
    /// `"claude"`, `"codex"`.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// Never fails: a failure is a [`Probe`] state.
    async fn probe(&self) -> Probe;
    async fn open(&self, config: SessionConfig) -> Result<Box<dyn AgentSession>, AgentError>;
}

/// One conversation with one agent. Dropping it stops the agent.
#[async_trait]
pub trait AgentSession: Send {
    /// Returns once the turn is accepted. Everything else arrives on `events`.
    async fn prompt(&mut self, turn: Turn) -> Result<(), AgentError>;
    fn events(&mut self) -> &mut mpsc::Receiver<AgentEvent>;
    async fn respond(&mut self, request: RequestId, decision: Decision) -> Result<(), AgentError>;
    /// False when nothing was running.
    async fn interrupt(&mut self) -> Result<bool, AgentError>;
    /// The agent's own id for this conversation, to resume it later. An agent that names the
    /// conversation itself may not have one until its first turn has started.
    fn native_id(&self) -> Option<&str>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub installed: bool,
    pub version: Option<String>,
    pub auth: Auth,
    pub models: Vec<Model>,
    /// What went wrong, or what the user should know (an untested version).
    pub note: Option<String>,
}

impl Probe {
    pub(crate) fn missing(note: impl Into<String>) -> Self {
        Self {
            installed: false,
            ..Self::unknown(note)
        }
    }

    /// Installed, but what it is and who is signed in couldn't be read: `note` says why.
    pub(crate) fn unknown(note: impl Into<String>) -> Self {
        Self {
            installed: true,
            version: None,
            auth: Auth::Unknown,
            models: Vec::new(),
            note: Some(note.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    SignedIn { method: String },
    SignedOut,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "testing", derive(ts_rs::TS))]
pub struct Model {
    pub id: String,
    pub name: String,
}

/// Whose login the agent runs on.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Credential {
    /// The agent's CLI owns the login; nit only probes it.
    External,
    /// An API key nit read from the keychain, handed to the agent in its environment.
    Key(String),
}

// Debug output reaches logs; the key must not.
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::External => f.write_str("External"),
            Self::Key(_) => f.write_str("Key(..)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    ReadOnly,
    /// Edits, confined to the session's `cwd`.
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effort {
    Low,
    Medium,
    High,
    XHigh,
    /// Claude's deepest; Codex stops at `XHigh`.
    Max,
}

/// nit's MCP endpoint and its per-run token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolServer {
    pub url: String,
    pub token: String,
    /// The tools it serves, which the agent may call without asking.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub cwd: PathBuf,
    pub access: Access,
    pub instructions: String,
    pub tools: Option<ToolServer>,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub credential: Credential,
    /// The login folder for a command-line agent's account: `CLAUDE_CONFIG_DIR` or `CODEX_HOME`.
    /// `None` is that agent's default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<PathBuf>,
    /// A `native_id` to pick up again.
    pub resume: Option<String>,
    /// JSON Schema for a structured answer.
    pub output: Option<Value>,
    /// Paths inside `cwd` (gitignore-style) the agent must not read, such as guideline files a
    /// pull request may have rewritten. Claude refuses them up front, and an ACP agent is refused
    /// when it asks. Codex can't be told, so it has no shell or file reader of its own: it reads
    /// only through nit's tools, whose search and `read_file` never serve a guideline file, and
    /// doesn't load the checkout's `AGENTS.md`.
    pub unreadable: Vec<String>,
}

/// What the user asks in one turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub text: String,
}

pub type ItemId = String;
pub type RequestId = String;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AgentEvent {
    /// A whole snapshot; upsert by id.
    Item(Item),
    /// Streamed text for an item, never stored.
    Delta {
        item: ItemId,
        text: String,
    },
    /// Needs `respond`.
    Request(Request),
    Usage(Usage),
    /// Exactly one per turn, always last.
    Done(Outcome),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub kind: ItemKind,
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Text(String),
    Reasoning(String),
    Tool { name: String, target: String },
    Edit { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Running,
    Done,
    Failed,
    Stopped,
}

/// The agent asks before acting. `resources` are the paths the action touches, when it names any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: RequestId,
    pub action: String,
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Once,
    Always,
    Reject,
}

/// Tokens one turn spent. `input_tokens` is all the input; of it, `cache_read_tokens` came from
/// the provider's prompt cache and `cache_write_tokens` went into it, priced apart from the rest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Status,
    pub failure: Option<Failure>,
    /// The answer in the session's `output` schema.
    pub structured: Option<Value>,
    /// Whether the session can take another turn.
    pub reusable: bool,
    /// What the turn cost, when the agent says (Claude does; Codex does not).
    pub cost_usd: Option<f64>,
}

impl Outcome {
    /// A turn that ended with `status`: the session can take another, and the cost isn't known.
    #[must_use]
    pub fn ended(status: Status, failure: Option<Failure>, structured: Option<Value>) -> Self {
        Self {
            status,
            failure,
            structured,
            reusable: true,
            cost_usd: None,
        }
    }

    /// A turn that failed for `class`, said in `message`.
    #[must_use]
    pub fn failed(class: FailureClass, message: impl Into<String>) -> Self {
        Self::ended(Status::Failed, Some(Failure::new(class, message)), None)
    }

    /// A turn the agent went away in: its session can't take another.
    #[must_use]
    pub fn lost(message: impl Into<String>) -> Self {
        Self {
            reusable: false,
            ..Self::failed(FailureClass::Transport, message)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub class: FailureClass,
    pub message: String,
}

impl Failure {
    #[must_use]
    pub fn new(class: FailureClass, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureClass {
    Auth,
    UsageLimit,
    Provider,
    Transport,
    Permission,
    Invalid,
    Unknown,
}

/// What a tool call is about, from its input: the file it touches or what it looks for.
pub(crate) fn target_of(input: &Value) -> String {
    let field = |key: &str| input[key].as_str().map(str::to_owned);
    [
        "file_path",
        "notebook_path",
        "path",
        // nit's own tools: the symbol, a place, the package, or what to look for.
        "name",
        "at",
        "package",
        "pattern",
        "query",
        "find",
        "command",
    ]
    .iter()
    .find_map(|key| field(key))
    .or_else(|| {
        let list = ["patterns", "at", "find"]
            .iter()
            .find_map(|key| input[key].as_array())?;
        let list: Vec<_> = list.iter().filter_map(Value::as_str).collect();
        Some(list.join(" | "))
    })
    .unwrap_or_default()
}

/// Why a session call could not be carried out. A turn that fails after it was accepted is not
/// an error: it ends in [`AgentEvent::Done`] with a [`Failure`].
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("the agent answered out of protocol: {0}")]
    Protocol(String),
    /// The agent said no, in a sentence to show as it is: it isn't signed in, or it has no
    /// such model.
    #[error("{0}")]
    Refused(String),
    #[error("a turn is already running")]
    Busy,
    #[error("no request {0:?} is waiting for an answer")]
    UnknownRequest(RequestId),
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::target_of;

    #[test]
    fn a_step_names_what_each_tool_is_about() {
        let cases = [
            (json!({"file_path": "/r/a.rs"}), "/r/a.rs"),
            (json!({"at": "src/a.ts:3-9"}), "src/a.ts:3-9"),
            (json!({"at": ["a.ts", "b.ts"]}), "a.ts | b.ts"),
            (json!({"name": "pay", "at": "src/pay.ts:12"}), "pay"),
            (
                json!({"find": ["status === 429", "Rate limit"]}),
                "status === 429 | Rate limit",
            ),
            (
                json!({"pattern": "throw new Response($$$)"}),
                "throw new Response($$$)",
            ),
            (
                json!({"package": "inngest", "find": "NonRetriableError"}),
                "inngest",
            ),
            (json!({"command": "ls"}), "ls"),
            (json!({}), ""),
        ];
        for (input, said) in cases {
            assert_eq!(target_of(&input), said, "{input}");
        }
    }
}
