//! JSON-RPC over an agent's lines, as the Codex app server and ACP agents both speak it: a call
//! is numbered, its answer comes back under that number, and everything else is the agent's own
//! to say. Each driver keeps its own reader for that; the calls and their answers are here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use crate::agent::AgentError;
use crate::transport::TransportError;

/// How long a call waits for its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// JSON-RPC's code for a method the other side doesn't have.
pub(crate) const NO_METHOD: i64 = -32601;
/// JSON-RPC's code for parameters that don't fit the method.
pub(crate) const INVALID: i64 = -32602;
/// JSON-RPC's code for a failure inside the side that answers.
pub(crate) const INTERNAL: i64 = -32603;
/// What ACP answers when the agent wants a sign-in first.
pub(crate) const AUTH_REQUIRED: i64 = -32000;

/// How one side writes its frames: JSON-RPC 2.0, or Codex's app server, which leaves out the
/// `"jsonrpc"` field.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frames {
    versioned: bool,
}

impl Frames {
    pub const ACP: Self = Self { versioned: true };
    pub const CODEX: Self = Self { versioned: false };

    fn frame(self, fields: Value) -> Value {
        let mut frame = serde_json::Map::new();
        if self.versioned {
            frame.insert("jsonrpc".into(), json!("2.0"));
        }
        if let Value::Object(fields) = fields {
            frame.extend(fields);
        }
        Value::Object(frame)
    }

    pub fn request(self, id: &Value, method: &str, params: Value) -> Value {
        self.frame(fields([
            ("id", id.clone()),
            ("method", method.into()),
            ("params", params),
        ]))
    }

    pub fn answer(self, id: &Value, result: Value) -> Value {
        self.frame(fields([("id", id.clone()), ("result", result)]))
    }

    pub fn refuse(self, id: &Value, code: i64, message: &str) -> Value {
        self.frame(json!({"id": id, "error": {"code": code, "message": message}}))
    }

    pub fn notify(self, method: &str, params: Value) -> Value {
        self.frame(fields([("method", method.into()), ("params", params)]))
    }
}

/// A JSON object of these fields, taking the values rather than copying them.
fn fields<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// Where a call's answer goes: the result, or the error the agent gave.
pub(crate) type Answer = oneshot::Sender<Result<Value, Value>>;
type Calls = Arc<Mutex<HashMap<u64, Answer>>>;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Maps of channels and ids: still sound after a panic elsewhere.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The calling side of one connection.
pub(crate) struct Rpc {
    pub out: mpsc::UnboundedSender<String>,
    next_id: Arc<AtomicU64>,
    calls: Calls,
    pub frames: Frames,
    /// Who is on the other end, for the error when it doesn't answer.
    who: &'static str,
}

impl Rpc {
    pub fn new(out: mpsc::UnboundedSender<String>, frames: Frames, who: &'static str) -> Self {
        Self {
            out,
            next_id: Arc::new(AtomicU64::new(1)),
            calls: Arc::default(),
            frames,
            who,
        }
    }

    /// The calls waiting for an answer, for the reader that gives them theirs ([`settle`]).
    pub fn waiting(&self) -> Waiting {
        Waiting(Arc::clone(&self.calls))
    }

    /// This side for the connection's own reader, which must not keep the connection open.
    pub fn weak(&self) -> WeakRpc {
        WeakRpc {
            out: self.out.downgrade(),
            next_id: Arc::clone(&self.next_id),
            frames: self.frames,
        }
    }

    pub fn send(&self, message: &Value) -> Result<(), AgentError> {
        self.out
            .send(message.to_string())
            .map_err(|_| AgentError::Transport(TransportError::Closed))
    }

    /// Sends a request and returns its id; the answer goes to `answer`, when one is given.
    pub fn request(
        &self,
        method: &str,
        params: &Value,
        answer: Option<Answer>,
    ) -> Result<u64, AgentError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Some(answer) = answer {
            lock(&self.calls).insert(id, answer);
        }
        self.send(&self.frames.request(&json!(id), method, params.clone()))?;
        Ok(id)
    }

    /// The answer to a request: its result, or the error the agent gave.
    pub async fn ask(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<Result<Value, Value>, AgentError> {
        let (tx, rx) = oneshot::channel();
        let id = self.request(method, params, Some(tx))?;
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => Err(AgentError::Transport(TransportError::Closed)),
            Err(_) => {
                lock(&self.calls).remove(&id);
                Err(AgentError::Protocol(format!(
                    "{} did not answer {method}",
                    self.who
                )))
            }
        }
    }

    /// The result of a request; an error the agent gave is the call's failure.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, AgentError> {
        self.ask(method, &params)
            .await?
            .map_err(|error| refused(method, &error))
    }
}

/// An [`Rpc`] that stops sending once the connection is dropped.
pub(crate) struct WeakRpc {
    out: mpsc::WeakUnboundedSender<String>,
    next_id: Arc<AtomicU64>,
    frames: Frames,
}

impl WeakRpc {
    /// Whether the connection was still there to send on.
    pub fn send(&self, message: &Value) -> bool {
        self.out
            .upgrade()
            .is_some_and(|out| out.send(message.to_string()).is_ok())
    }

    /// Sends a request whose answer the reader itself takes; its id, when it was sent.
    pub fn request(&self, method: &str, params: Value) -> Option<u64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.send(&self.frames.request(&json!(id), method, params))
            .then_some(id)
    }
}

/// An error the agent answered a call with, in its own words.
pub(crate) fn refused(method: &str, error: &Value) -> AgentError {
    let why = error["message"].as_str().unwrap_or("failed");
    AgentError::Protocol(format!("{method}: {why}"))
}

/// The reader's side of the calls: it gives each answer to the call waiting for it.
pub(crate) struct Waiting(Calls);

impl Waiting {
    /// Gives an answer frame to the call waiting for it; `false` when none is.
    pub fn settle(&self, frame: &Value) -> bool {
        let waiting = frame["id"]
            .as_u64()
            .and_then(|id| lock(&self.0).remove(&id));
        let Some(waiting) = waiting else {
            return false;
        };
        let _ = waiting.send(match frame.get("error") {
            Some(error) => Err(error.clone()),
            None => Ok(frame["result"].clone()),
        });
        true
    }

    /// The agent went away: every call still waiting fails as closed.
    pub fn close(&self) {
        lock(&self.0).clear();
    }
}

/// The next frame the agent sent, skipping lines that aren't JSON. `Err` is why there are no
/// more: the agent went away.
pub(crate) async fn next_frame(
    inbound: &mut mpsc::UnboundedReceiver<Result<String, TransportError>>,
) -> Result<Value, String> {
    loop {
        match inbound.recv().await {
            Some(Ok(line)) => {
                if let Ok(frame) = serde_json::from_str(&line) {
                    return Ok(frame);
                }
            }
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err(TransportError::Closed.to_string()),
        }
    }
}
