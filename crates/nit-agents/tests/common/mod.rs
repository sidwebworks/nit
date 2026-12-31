//! Drive an adapter from a recorded transcript instead of a real agent.
#![allow(dead_code)] // each test binary uses its own part of this
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test helpers: a failure here is a failed test

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use nit_agents::transport::{Launch, ReplayTransport, Spawner, Transport, TransportError};
use nit_agents::{Access, AgentEvent, AgentSession, Credential, Outcome, SessionConfig};

/// A spawner that plays `transcript`, and the launches it was asked for.
pub fn replay(transcript: &'static str) -> (Spawner, Arc<Mutex<Vec<Launch>>>) {
    let launches = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&launches);
    let spawner: Spawner = Arc::new(move |launch| {
        seen.lock().unwrap().push(launch.clone());
        Ok(Box::new(ReplayTransport::from_ndjson(transcript)?) as Box<dyn Transport>)
    });
    (spawner, launches)
}

pub fn not_installed() -> Spawner {
    Arc::new(|launch| {
        Err(TransportError::NotInstalled {
            program: launch.program.clone(),
        })
    })
}

pub fn config(cwd: &str, access: Access) -> SessionConfig {
    SessionConfig {
        cwd: PathBuf::from(cwd),
        access,
        instructions: "Be brief.".into(),
        tools: None,
        model: Some("haiku".into()),
        effort: None,
        credential: Credential::External,
        config_dir: None,
        resume: None,
        output: None,
        unreadable: Vec::new(),
    }
}

pub async fn next(session: &mut dyn AgentSession) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(5), session.events().recv())
        .await
        .expect("the adapter went quiet")
        .expect("the event stream closed before Done")
}

/// Every event up to and including `Done`.
pub async fn finish(session: &mut dyn AgentSession) -> (Vec<AgentEvent>, Outcome) {
    let mut events = Vec::new();
    loop {
        let event = next(session).await;
        if let AgentEvent::Done(outcome) = &event {
            let outcome = outcome.clone();
            events.push(event);
            return (events, outcome);
        }
        events.push(event);
    }
}

/// What an adapter did to its agent: every line it sent, and whether it killed it.
#[derive(Default)]
pub struct Seen {
    pub sent: Mutex<Vec<String>>,
    pub killed: AtomicBool,
}

impl Seen {
    pub fn sent(&self, needle: &str) -> bool {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(needle))
    }

    pub fn killed(&self) -> bool {
        self.killed.load(Ordering::SeqCst)
    }
}

struct Watched {
    inner: ReplayTransport,
    seen: Arc<Seen>,
}

#[async_trait]
impl Transport for Watched {
    async fn send(&mut self, line: &str) -> Result<(), TransportError> {
        self.seen.sent.lock().unwrap().push(line.to_owned());
        self.inner.send(line).await
    }

    async fn recv(&mut self) -> Result<Option<String>, TransportError> {
        self.inner.recv().await
    }

    async fn kill(&mut self) {
        self.seen.killed.store(true, Ordering::SeqCst);
        self.inner.kill().await;
    }
}

/// Like [`replay`], for a transcript built in the test, watching what the adapter does.
pub fn watched(transcript: String) -> (Spawner, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let watching = Arc::clone(&seen);
    let spawner: Spawner = Arc::new(move |_| {
        let inner = ReplayTransport::from_ndjson(&transcript)?;
        Ok(Box::new(Watched {
            inner,
            seen: Arc::clone(&watching),
        }) as Box<dyn Transport>)
    });
    (spawner, seen)
}

/// The transcript up to the first line containing `cut`, then the agent exits.
pub fn dies_before(transcript: &str, cut: &str) -> String {
    let kept: Vec<_> = transcript
        .lines()
        .take_while(|line| !line.contains(cut))
        .collect();
    format!("{}\n{{\"exit\": 1}}\n", kept.join("\n"))
}

/// Waits for `done` to hold, failing the test after five seconds.
pub async fn eventually(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it never happened");
}
