//! One of nit's agents (Claude Code, Codex) served as an Agent Client Protocol agent: the other
//! side of `acp.rs`. An editor that speaks ACP starts `nit acp claude` and gets the agent's
//! own CLI behind it, with no adapter to install. One JSON-RPC message per line on `input` and
//! `output`; one turn runs at a time. The first version: sessions, prompts, streamed text and
//! thoughts, tool calls, permission requests and cancel. The agent keeps its own model and
//! sign-in.

use std::collections::HashMap;

use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::agent::{
    Access, AgentDriver, AgentEvent, AgentSession, Auth, Credential, Decision, FailureClass, Item,
    ItemKind, Probe, SessionConfig, Status, Turn,
};
use crate::rpc::{Frames, AUTH_REQUIRED, INTERNAL, INVALID, NO_METHOD};

/// Sessions kept between turns; opening one more lets the oldest go, agent and all.
const MAX_SESSIONS: usize = 8;

/// The turn being run: its session, taken out of the others while it runs.
struct Running {
    id: String,
    /// The id of the client's `session/prompt`, answered when the turn ends.
    prompt: Value,
    session: Box<dyn AgentSession>,
    /// Items whose text was streamed, and whether each is a thought.
    streamed: HashMap<String, bool>,
    /// Tool calls the client has been told of.
    told: Vec<String>,
}

struct Server<'a, W> {
    driver: &'a dyn AgentDriver,
    output: W,
    sessions: HashMap<String, Box<dyn AgentSession>>,
    /// The agent as it was found installed and signed in, asked once.
    probe: Option<Probe>,
    running: Option<Running>,
    /// Permission questions put to the client: nit's request id, by the JSON-RPC id asked with.
    asked: HashMap<u64, String>,
    next_id: u64,
}

/// Serves `driver` over ACP until `input` closes.
///
/// # Errors
/// When `output` can't be written.
pub async fn serve(
    driver: &dyn AgentDriver,
    input: impl AsyncBufRead + Unpin,
    output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut lines = input.lines();
    let mut server = Server {
        driver,
        output,
        sessions: HashMap::new(),
        probe: None,
        running: None,
        asked: HashMap::new(),
        next_id: 1,
    };
    loop {
        let event = async {
            match server.running.as_mut() {
                Some(running) => running.session.events().recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            line = lines.next_line() => match line? {
                Some(line) => {
                    if let Ok(message) = serde_json::from_str::<Value>(&line) {
                        server.heard(&message).await?;
                    }
                }
                None => return Ok(()),
            },
            event = event => server.happened(event).await?,
        }
    }
}

impl<W: AsyncWrite + Unpin> Server<'_, W> {
    async fn send(&mut self, message: &Value) -> std::io::Result<()> {
        self.output
            .write_all(format!("{message}\n").as_bytes())
            .await?;
        self.output.flush().await
    }

    async fn answer(&mut self, id: &Value, result: Value) -> std::io::Result<()> {
        self.send(&Frames::ACP.answer(id, result)).await
    }

    async fn refuse(&mut self, id: &Value, code: i64, why: &str) -> std::io::Result<()> {
        self.send(&Frames::ACP.refuse(id, code, why)).await
    }

    async fn update(&mut self, session: &str, update: Value) -> std::io::Result<()> {
        let params = json!({"sessionId": session, "update": update});
        self.send(&Frames::ACP.notify("session/update", params))
            .await
    }

    /// A message from the client: a request, a notification, or its answer to a question.
    async fn heard(&mut self, message: &Value) -> std::io::Result<()> {
        let (id, params) = (&message["id"], &message["params"]);
        let Some(method) = message["method"].as_str() else {
            return self.decided(message).await;
        };
        match method {
            "initialize" => {
                let hello = json!({
                    "protocolVersion": 1,
                    "agentInfo": {"name": format!("nit-{}", self.driver.id()), "title": self.driver.name(), "version": env!("CARGO_PKG_VERSION")},
                    "agentCapabilities": {"loadSession": false, "mcpCapabilities": {"http": false, "sse": false}},
                    "authMethods": [],
                });
                self.answer(id, hello).await
            }
            "session/new" => self.open(id, params).await,
            "session/prompt" => self.prompt(id, params).await,
            "session/cancel" => {
                let running = self.running.as_mut();
                if let Some(running) = running.filter(|r| params["sessionId"] == r.id.as_str()) {
                    let _ = running.session.interrupt().await;
                }
                Ok(())
            }
            // A notification nit doesn't know needs no answer; a request does.
            _ if id.is_null() => Ok(()),
            _ => {
                self.refuse(id, NO_METHOD, "nit's agent doesn't offer this")
                    .await
            }
        }
    }

    async fn open(&mut self, id: &Value, params: &Value) -> std::io::Result<()> {
        let Some(cwd) = params["cwd"].as_str() else {
            return self.refuse(id, INVALID, "session/new needs cwd").await;
        };
        let probe = match self.probe.take() {
            Some(probe) => probe,
            None => self.driver.probe().await,
        };
        if !probe.installed || probe.auth == Auth::SignedOut {
            let name = self.driver.name();
            let why = if probe.installed {
                format!("{name} isn't signed in: sign in with its own command, then try again")
            } else {
                format!("{name} isn't installed")
            };
            // Not kept: the user may sign in and ask again.
            return self.refuse(id, AUTH_REQUIRED, &why).await;
        }
        self.probe = Some(probe);
        let config = SessionConfig {
            cwd: cwd.into(),
            access: Access::Edit,
            instructions: String::new(),
            tools: None,
            model: None,
            effort: None,
            credential: Credential::External,
            config_dir: None,
            resume: None,
            output: None,
            unreadable: Vec::new(),
        };
        match self.driver.open(config).await {
            Ok(session) => {
                let name = format!("nit-{}", self.next_id);
                self.next_id += 1;
                if self.sessions.len() >= MAX_SESSIONS {
                    // The oldest opened goes, not the least used; an LRU if editors keep many.
                    let number = |name: &String| name["nit-".len()..].parse::<u64>().unwrap_or(0);
                    let oldest = self.sessions.keys().min_by_key(|n| number(n)).cloned();
                    if let Some(oldest) = oldest {
                        self.sessions.remove(&oldest);
                    }
                }
                self.sessions.insert(name.clone(), session);
                self.answer(id, json!({"sessionId": name})).await
            }
            Err(e) => self.refuse(id, INTERNAL, &e.to_string()).await,
        }
    }

    async fn prompt(&mut self, id: &Value, params: &Value) -> std::io::Result<()> {
        let name = params["sessionId"].as_str().unwrap_or_default();
        if self.running.is_some() {
            return self.refuse(id, INVALID, "a turn is already running").await;
        }
        let Some(mut session) = self.sessions.remove(name) else {
            return self.refuse(id, INVALID, "no such session").await;
        };
        // Text and links only: what every agent of nit's reads.
        let blocks = params["prompt"].as_array();
        let text: Vec<&str> = blocks
            .into_iter()
            .flatten()
            .filter_map(|block| block["text"].as_str().or(block["uri"].as_str()))
            .collect();
        if let Err(e) = session
            .prompt(Turn {
                text: text.join("\n"),
            })
            .await
        {
            self.sessions.insert(name.to_owned(), session);
            return self.refuse(id, INTERNAL, &e.to_string()).await;
        }
        self.running = Some(Running {
            id: name.to_owned(),
            prompt: id.clone(),
            session,
            streamed: HashMap::new(),
            told: Vec::new(),
        });
        Ok(())
    }

    /// The client's answer to a permission question.
    async fn decided(&mut self, message: &Value) -> std::io::Result<()> {
        let asked = message["id"].as_u64().and_then(|id| self.asked.remove(&id));
        let (Some(request), Some(running)) = (asked, self.running.as_mut()) else {
            return Ok(());
        };
        let decision = match message["result"]["outcome"]["optionId"].as_str() {
            Some("once") => Decision::Once,
            Some("always") => Decision::Always,
            // Rejected, cancelled, or an answer nit can't read: the action doesn't happen.
            _ => Decision::Reject,
        };
        let _ = running.session.respond(request, decision).await;
        Ok(())
    }

    /// Something the running turn's agent did.
    async fn happened(&mut self, event: Option<AgentEvent>) -> std::io::Result<()> {
        let Some(running) = self.running.as_mut() else {
            return Ok(());
        };
        let session = running.id.clone();
        match event {
            Some(AgentEvent::Delta { item, text }) => {
                let thought = *running.streamed.entry(item).or_insert(false);
                self.update(&session, chunk(thought, &text)).await
            }
            Some(AgentEvent::Item(item)) => {
                let update = running.item(&item);
                match update {
                    Some(update) => self.update(&session, update).await,
                    None => Ok(()),
                }
            }
            Some(AgentEvent::Request(request)) => {
                let id = self.next_id;
                self.next_id += 1;
                self.asked.insert(id, request.id.clone());
                let locations: Vec<Value> = request
                    .resources
                    .iter()
                    .map(|p| json!({"path": p}))
                    .collect();
                let params = json!({
                    "sessionId": session,
                    "toolCall": {"toolCallId": request.id, "title": request.action, "locations": locations},
                    "options": [
                        {"optionId": "once", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                        {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
                    ],
                });
                self.send(&Frames::ACP.request(&json!(id), "session/request_permission", params))
                    .await
            }
            Some(AgentEvent::Usage(_)) => Ok(()),
            Some(AgentEvent::Done(outcome)) => {
                let Some(done) = self.running.take() else {
                    return Ok(());
                };
                self.asked.clear();
                if outcome.reusable {
                    self.sessions.insert(done.id, done.session);
                }
                match (outcome.status, outcome.failure) {
                    (Status::Stopped, _) => {
                        self.answer(&done.prompt, json!({"stopReason": "cancelled"}))
                            .await
                    }
                    (_, Some(failure)) => {
                        let code = if failure.class == FailureClass::Auth {
                            AUTH_REQUIRED
                        } else {
                            INTERNAL
                        };
                        self.refuse(&done.prompt, code, &failure.message).await
                    }
                    _ => {
                        self.answer(&done.prompt, json!({"stopReason": "end_turn"}))
                            .await
                    }
                }
            }
            // The agent went away mid-turn.
            None => {
                let Some(done) = self.running.take() else {
                    return Ok(());
                };
                self.refuse(&done.prompt, INTERNAL, "the agent stopped")
                    .await
            }
        }
    }
}

fn chunk(thought: bool, text: &str) -> Value {
    let kind = if thought {
        "agent_thought_chunk"
    } else {
        "agent_message_chunk"
    };
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

impl Running {
    /// What the client should hear of an item's snapshot, if anything.
    fn item(&mut self, item: &Item) -> Option<Value> {
        let status = match item.status {
            Status::Running => "in_progress",
            Status::Done => "completed",
            Status::Failed | Status::Stopped => "failed",
        };
        match &item.kind {
            ItemKind::Text(text) | ItemKind::Reasoning(text) => {
                let thought = matches!(item.kind, ItemKind::Reasoning(_));
                // Text that was streamed has been heard; a snapshot that starts an item only
                // says what kind the stream to come is.
                let streamed = self.streamed.insert(item.id.clone(), thought).is_some();
                (!streamed && item.status == Status::Done && !text.is_empty())
                    .then(|| chunk(thought, text))
            }
            ItemKind::Tool { .. } | ItemKind::Edit { .. } => {
                let (title, kind, path) = match &item.kind {
                    ItemKind::Edit { path } => {
                        (format!("Edit {path}"), "edit", Some(path.as_str()))
                    }
                    ItemKind::Tool { name, target } if target.is_empty() => {
                        (name.clone(), "other", None)
                    }
                    ItemKind::Tool { name, target } => (format!("{name} {target}"), "other", None),
                    _ => return None,
                };
                let first = !self.told.contains(&item.id);
                if first {
                    self.told.push(item.id.clone());
                }
                let locations: Vec<Value> = path.into_iter().map(|p| json!({"path": p})).collect();
                Some(json!({
                    "sessionUpdate": if first { "tool_call" } else { "tool_call_update" },
                    "toolCallId": item.id,
                    "title": title,
                    "kind": kind,
                    "status": status,
                    "locations": locations,
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::io::BufReader;
    use tokio::sync::mpsc;

    use super::*;
    use crate::agent::{AgentError, Probe, RequestId};

    #[derive(Default)]
    struct Counted {
        probes: AtomicUsize,
    }

    struct Idle(mpsc::Receiver<AgentEvent>);

    #[async_trait]
    impl AgentDriver for Counted {
        fn id(&self) -> &'static str {
            "counted"
        }
        fn name(&self) -> &'static str {
            "Counted"
        }
        async fn probe(&self) -> Probe {
            self.probes.fetch_add(1, Ordering::SeqCst);
            Probe {
                installed: true,
                version: None,
                auth: Auth::Unknown,
                models: Vec::new(),
                note: None,
            }
        }
        async fn open(&self, _: SessionConfig) -> Result<Box<dyn AgentSession>, AgentError> {
            Ok(Box::new(Idle(mpsc::channel(1).1)))
        }
    }

    #[async_trait]
    impl AgentSession for Idle {
        async fn prompt(&mut self, _: Turn) -> Result<(), AgentError> {
            Ok(())
        }
        fn events(&mut self) -> &mut mpsc::Receiver<AgentEvent> {
            &mut self.0
        }
        async fn respond(&mut self, _: RequestId, _: Decision) -> Result<(), AgentError> {
            Ok(())
        }
        async fn interrupt(&mut self) -> Result<bool, AgentError> {
            Ok(false)
        }
        fn native_id(&self) -> Option<&str> {
            None
        }
    }

    #[tokio::test]
    async fn the_agent_is_probed_once_and_the_oldest_session_goes_past_the_cap() {
        let prompt = |session: &str| json!({"jsonrpc": "2.0", "id": 99, "method": "session/prompt", "params": {"sessionId": session, "prompt": []}});
        let input: String = (1..=MAX_SESSIONS + 1)
            .map(|id| json!({"jsonrpc": "2.0", "id": id, "method": "session/new", "params": {"cwd": "/w"}}))
            .chain([prompt("nit-1")])
            .map(|line| line.to_string() + "\n")
            .collect();
        let driver = Counted::default();
        let mut output = Vec::new();
        serve(&driver, BufReader::new(input.as_bytes()), &mut output)
            .await
            .unwrap();
        assert_eq!(driver.probes.load(Ordering::SeqCst), 1);
        let answers: Vec<Value> = output
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect();
        let last = answers.last().unwrap();
        assert_eq!(last["id"], 99);
        assert_eq!(last["error"]["message"], "no such session");
    }
}
