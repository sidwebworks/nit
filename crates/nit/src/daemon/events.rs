//! `/api/v1/events`: a page's one WebSocket (`plans/http-api-v1.md`). It hears the topics it
//! subscribes to (nit itself, a review, an operation), says whether it is seen and what is being
//! written in it, and asks the typed requests about a review ([`crate::server::ops`]).
//!
//! The requests come here, not each as an HTTP request: a browser sends six requests at once to
//! one address, shared by every tab, so a few slow answers (what a big change can break) held up
//! everything else. Here each is answered as soon as it is ready, and one the page no longer
//! wants is dropped.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};

use super::operations::{self, OperationState};
use super::Daemon;
use crate::server::ops::{self, Steps};
use crate::server::{self, fail, ApiError, Problem, Shared};
use nit_app::sync::lock;
use nit_app::types::LiveEvent;

/// What a page says.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientFrame {
    /// Hear a topic; `after`, the last cursor heard on it, resumes from there.
    Subscribe {
        topic: String,
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        after: Option<String>,
    },
    Unsubscribe {
        topic: String,
    },
    /// A typed request (`ops.rs`), by a number the page picks.
    Request {
        id: u64,
        op: String,
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        review: Option<String>,
        #[serde(default)]
        #[cfg_attr(test, ts(type = "unknown"))]
        input: Value,
    },
    /// The page no longer wants a request's answer: its work stops.
    Cancel {
        id: u64,
    },
    /// Whether the page is visible, and is the window in front.
    Presence {
        visible: bool,
        focused: bool,
    },
    /// The drafts being written in the page: your coding agent isn't handed those.
    Writing {
        review: String,
        drafts: Vec<String>,
    },
    Ping,
}

/// What the server says.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServerFrame {
    /// The topic is heard. Not `resumed`: events were missed, and the page reads its state again.
    Subscribed {
        topic: String,
        resumed: bool,
    },
    /// Written by [`event_frame`] around the event's JSON as it was told; the variant says its
    /// type for the page.
    #[cfg_attr(not(test), allow(dead_code))]
    Event {
        topic: String,
        cursor: String,
        #[cfg_attr(
            test,
            ts(
                type = "import(\"./wire\").LiveEvent | { type: \"operation\"; operation: Operation }"
            )
        )]
        event: Value,
    },
    /// The topic stopped: the review closed, or was opened again. Subscribing again reopens it.
    Ended {
        topic: String,
        #[cfg_attr(test, ts(optional))]
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<Problem>,
    },
    /// A step of a request that reports them (`review.load`).
    Progress {
        id: u64,
        #[cfg_attr(
            test,
            ts(type = "{ start?: string; done?: string; detail?: string; ms?: number }")
        )]
        step: Value,
    },
    Result {
        id: u64,
        #[cfg_attr(test, ts(type = "unknown"))]
        output: Value,
    },
    Problem {
        id: u64,
        problem: Problem,
    },
    Pong,
}

impl ServerFrame {
    fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// An event frame written around `event`, JSON already: a review's patch event is megabytes, not
/// to be parsed again to be sent.
fn event_frame(topic: &str, cursor: &str, event: &str) -> String {
    let quoted = |s: &str| serde_json::to_string(s).unwrap_or_default();
    format!(
        r#"{{"type":"event","topic":{},"cursor":{},"event":{event}}}"#,
        quoted(topic),
        quoted(cursor)
    )
}

/// The upgrade to a page's connection.
pub(super) async fn connect(State(d): State<Arc<Daemon>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| run(d, socket))
}

/// The reviews this connection is subscribed to, each with its page's place among the review's
/// writers: what a `writing` frame is told to.
type Watching = Arc<Mutex<HashMap<String, (Shared, u64)>>>;

/// One page's connection.
struct Connection {
    d: Arc<Daemon>,
    out: mpsc::UnboundedSender<String>,
    topics: HashMap<String, AbortHandle>,
    requests: HashMap<u64, AbortHandle>,
    running: JoinSet<()>,
    /// Whether the page is visible: every review it watches counts it.
    visible: watch::Sender<bool>,
    /// Whether it said it is the window in front.
    focused: bool,
    watching: Watching,
}

impl Connection {
    fn send(&self, frame: &ServerFrame) {
        let _ = self.out.send(frame.text());
    }

    fn said(&mut self, frame: ClientFrame) {
        match frame {
            ClientFrame::Subscribe { topic, after } => self.subscribe(topic, after),
            ClientFrame::Unsubscribe { topic } => {
                if let Some(task) = self.topics.remove(&topic) {
                    task.abort();
                }
            }
            ClientFrame::Request {
                id,
                op,
                review,
                input,
            } => self.request(id, op, review, input),
            ClientFrame::Cancel { id } => {
                if let Some(task) = self.requests.remove(&id) {
                    task.abort();
                }
            }
            ClientFrame::Presence { visible, focused } => {
                self.visible.send_replace(visible);
                if focused != self.focused {
                    self.focused = focused;
                    self.d.notifier.set_focused(focused);
                }
            }
            ClientFrame::Writing { review, drafts } => {
                if let Some((s, page)) = lock(&self.watching).get(&review) {
                    lock(&s.desk).writing.says(*page, drafts);
                }
            }
            ClientFrame::Ping => self.send(&ServerFrame::Pong),
        }
    }

    fn subscribe(&mut self, topic: String, after: Option<String>) {
        if let Some(was) = self.topics.remove(&topic) {
            was.abort();
        }
        let out = self.out.clone();
        let task = if topic == "nit" {
            self.running.spawn(follow_nit(out))
        } else if let Some(id) = topic.strip_prefix("review:") {
            let (d, id) = (Arc::clone(&self.d), id.to_owned());
            let (visible, watching) = (self.visible.subscribe(), Arc::clone(&self.watching));
            self.running
                .spawn(follow_review(d, id, after, out, visible, watching))
        } else if let Some(id) = topic.strip_prefix("operation:") {
            self.running
                .spawn(follow_operation(Arc::clone(&self.d), id.to_owned(), out))
        } else {
            let problem = fail(404, "There's no such topic.").problem();
            self.send(&ServerFrame::Ended {
                topic,
                problem: Some(problem),
            });
            return;
        };
        self.topics.insert(topic, task);
    }

    fn request(&mut self, id: u64, op: String, review: Option<String>, input: Value) {
        let (d, out) = (Arc::clone(&self.d), self.out.clone());
        let task = self.running.spawn(async move {
            let steps: Steps = {
                let out = out.clone();
                Arc::new(move |step: Value| {
                    let _ = out.send(ServerFrame::Progress { id, step }.text());
                })
            };
            // A request that broke nit's reading is answered too: the page would wait for good.
            let answer = std::panic::AssertUnwindSafe(answer(&d, &op, review, input, steps))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(fail(500, "Something went wrong in nit.")));
            let frame = match answer {
                Ok(output) => ServerFrame::Result { id, output },
                Err(e) => ServerFrame::Problem {
                    id,
                    problem: e.problem(),
                },
            };
            // The connection closed: nobody to tell.
            let _ = out.send(frame.text());
        });
        self.requests.insert(id, task);
    }

    /// Lets go of what ended, so a page open all day doesn't pile them up.
    fn ended(&mut self) {
        while self.running.try_join_next().is_some() {}
        self.requests.retain(|_, task| !task.is_finished());
        self.topics.retain(|_, task| !task.is_finished());
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Nobody is looking at a page that is gone.
        if self.focused {
            self.d.notifier.set_focused(false);
        }
    }
}

/// The answer to request `op`: about review `review`, or nit's own when it needs none.
async fn answer(
    d: &Arc<Daemon>,
    op: &str,
    review: Option<String>,
    input: Value,
    steps: Steps,
) -> Result<Value, ApiError> {
    if op == "languageServer.check" && review.is_none() {
        let input =
            serde_json::from_value(input).map_err(|e| fail(400, format!("invalid input: {e}")))?;
        let checked = server::languages::check(&input);
        return serde_json::to_value(checked).map_err(server::internal);
    }
    let Some(found) = ops::REVIEW.get(op) else {
        return Err(fail(404, format!("There's no request \"{op}\".")));
    };
    let Some(review) = review else {
        return Err(fail(400, format!("\"{op}\" is about a review: name it.")));
    };
    let open = d.review_or(&review).await?;
    *lock(&open.state.last_used) = Instant::now();
    server::timed(op, found.run(Arc::clone(&open.state), input, steps)).await
}

/// `nit`: this nit's version first, then the update offer and the notifications every page hears.
async fn follow_nit(out: mpsc::UnboundedSender<String>) {
    let topic = "nit";
    let send = |line: &str| out.send(event_frame(topic, "", line)).is_ok();
    let _ = out.send(
        ServerFrame::Subscribed {
            topic: topic.into(),
            resumed: false,
        }
        .text(),
    );
    let hello = LiveEvent::Hello {
        version: crate::this_nit::VERSION.to_owned(),
        build: crate::this_nit::build(),
    };
    let (offer, mut updates) = nit_app::upgrade::listen();
    let first = serde_json::to_string(&hello).ok().into_iter().chain(offer);
    for line in first {
        if !send(&line) {
            return;
        }
    }
    loop {
        match updates.recv().await {
            Ok(line) => {
                if !send(&line) {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// Counts a page subscribed to a review, whether it is visible and what is being written in it,
/// for as long as it is held.
struct Watcher {
    review: Shared,
    visible: bool,
    page: u64,
    watching: Watching,
}

impl Watcher {
    fn new(review: &Shared, watching: &Watching) -> Self {
        review.sockets.fetch_add(1, Ordering::SeqCst);
        let page = lock(&review.desk).writing.page();
        lock(watching).insert(review.id.clone(), (Arc::clone(review), page));
        Self {
            review: Arc::clone(review),
            visible: false,
            page,
            watching: Arc::clone(watching),
        }
    }

    fn set_visible(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.review.watched.visible.fetch_add(1, Ordering::SeqCst);
        } else {
            self.review.watched.visible.fetch_sub(1, Ordering::SeqCst);
        }
        server::watch::on_visibility(&self.review);
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.set_visible(false);
        lock(&self.review.desk)
            .writing
            .left(self.page, Instant::now());
        lock(&self.watching).remove(&self.review.id);
        self.review.sockets.fetch_sub(1, Ordering::SeqCst);
        *lock(&self.review.last_used) = Instant::now();
    }
}

/// `review:{id}`: the review's events, from `after` when it can be resumed, else from what the
/// current agent run and the watcher already said. Opens the review when it was closed.
async fn follow_review(
    d: Arc<Daemon>,
    id: String,
    after: Option<String>,
    out: mpsc::UnboundedSender<String>,
    mut visible: watch::Receiver<bool>,
    watching: Watching,
) {
    let topic = format!("review:{id}");
    let ended = |problem: Option<Problem>| {
        let _ = out.send(
            ServerFrame::Ended {
                topic: topic.clone(),
                problem,
            }
            .text(),
        );
    };
    let s = match d.review_or(&id).await {
        Ok(open) => open.state,
        Err(e) => return ended(Some(e.problem())),
    };
    let mut watcher = Watcher::new(&s, &watching);
    watcher.set_visible(*visible.borrow());
    let mut stopping = s.stopping.subscribe();
    // Closed between finding the review and getting here (it was idle, or refreshed): nothing
    // will ever be said on it. The page subscribes again, to the review as it opens next.
    if *stopping.borrow() {
        return ended(None);
    }
    let (missed, mut next, latest) = s.events.resume(after.as_deref());
    let send = |seq: u64, line: &str| {
        out.send(event_frame(&topic, &s.events.cursor(seq), line))
            .is_ok()
    };
    let _ = out.send(
        ServerFrame::Subscribed {
            topic: topic.clone(),
            resumed: missed.is_some(),
        }
        .text(),
    );
    if let Some(missed) = missed {
        for (seq, line) in missed {
            if !send(seq, &line) {
                return;
            }
        }
    } else {
        // What a page that missed events hears first: the agent's run so far, and the change
        // underneath the review it was told of. Each with the cursor of the latest event, so
        // resuming from it hears only what came after.
        let snapshot = s
            .agent
            .replay()
            .into_iter()
            .chain(lock(&s.watched.page).told.clone())
            .filter_map(|e| serde_json::to_string(&e).ok());
        for line in snapshot {
            if out.send(event_frame(&topic, &latest, &line)).is_err() {
                return;
            }
        }
    }
    loop {
        tokio::select! {
            told = next.recv() => match told {
                Ok((seq, line)) => if !send(seq, &line) { return },
                // Fell behind: the page subscribes again and resumes, or reads its state again.
                Err(broadcast::error::RecvError::Lagged(_) | broadcast::error::RecvError::Closed) => return ended(None),
            },
            _ = stopping.changed() => return ended(None),
            changed = visible.changed() => {
                if changed.is_err() { return }
                let now = *visible.borrow();
                watcher.set_visible(now);
            }
        }
    }
}

/// `operation:{id}`: its record now, then each change to it until it ends.
async fn follow_operation(d: Arc<Daemon>, id: String, out: mpsc::UnboundedSender<String>) {
    let topic = format!("operation:{id}");
    // Listening before reading: a change between the two is heard, not lost.
    let mut changes = d.operations.listen();
    let now = match operations::find(&d.settings, &id) {
        Ok(Some(op)) => op,
        Ok(None) => {
            let problem = fail(404, "There's no such operation.").problem();
            let _ = out.send(
                ServerFrame::Ended {
                    topic,
                    problem: Some(problem),
                }
                .text(),
            );
            return;
        }
        Err(e) => {
            let _ = out.send(
                ServerFrame::Ended {
                    topic,
                    problem: Some(e.problem()),
                }
                .text(),
            );
            return;
        }
    };
    let send = |op: &operations::Operation| {
        let event = serde_json::json!({ "type": "operation", "operation": op }).to_string();
        out.send(event_frame(&topic, &op.updated_at.to_string(), &event))
            .is_ok()
    };
    let _ = out.send(
        ServerFrame::Subscribed {
            topic: topic.clone(),
            resumed: false,
        }
        .text(),
    );
    if !send(&now) || now.state != OperationState::Running {
        return;
    }
    loop {
        match changes.recv().await {
            Ok(op) if op.id == id => {
                if !send(&op) || op.state != OperationState::Running {
                    return;
                }
            }
            Ok(_) => {}
            // Fell behind: the record as it is now says where it got to.
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if let Ok(Some(op)) = operations::find(&d.settings, &id) {
                    if !send(&op) || op.state != OperationState::Running {
                        return;
                    }
                }
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

async fn run(d: Arc<Daemon>, mut socket: WebSocket) {
    let (out, mut outgoing) = mpsc::unbounded_channel();
    let mut connection = Connection {
        d: Arc::clone(&d),
        out,
        topics: HashMap::new(),
        requests: HashMap::new(),
        running: JoinSet::new(),
        // A page counts as visible until it says otherwise.
        visible: watch::Sender::new(true),
        focused: false,
        watching: Watching::default(),
    };
    let mut stopping = d.stopping.subscribe();
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        tokio::select! {
            Some(line) = outgoing.recv() => {
                if socket.send(Message::Text(line.into())).await.is_err() { return }
                connection.ended();
            }
            _ = stopping.changed() => return,
            // Anything the page isn't known to say is ignored, and a close ends the connection.
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    if let Ok(frame) = serde_json::from_str::<ClientFrame>(&text) {
                        connection.said(frame);
                    }
                }
                Some(Ok(_)) => {}
                _ => return,
            },
            _ = ping.tick() => if socket.send(Message::Ping(Vec::new().into())).await.is_err() { return },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_page_says_is_told_apart() {
        let said = |text: &str| serde_json::from_str::<ClientFrame>(text);
        assert!(matches!(
            said(r#"{"type":"subscribe","topic":"review:abc","after":"e.3"}"#),
            Ok(ClientFrame::Subscribe { topic, after: Some(after) }) if topic == "review:abc" && after == "e.3"
        ));
        assert!(matches!(
            said(
                r#"{"type":"request","id":3,"op":"file.read","review":"abc","input":{"path":"a"}}"#
            ),
            Ok(ClientFrame::Request {
                id: 3,
                review: Some(_),
                ..
            })
        ));
        assert!(matches!(
            said(r#"{"type":"request","id":4,"op":"languageServer.check"}"#),
            Ok(ClientFrame::Request {
                id: 4,
                review: None,
                input: Value::Null,
                ..
            })
        ));
        assert!(matches!(
            said(r#"{"type":"presence","visible":false,"focused":true}"#),
            Ok(ClientFrame::Presence {
                visible: false,
                focused: true
            })
        ));
        assert!(matches!(
            said(r#"{"type":"writing","review":"abc","drafts":["c_1"]}"#),
            Ok(ClientFrame::Writing { drafts, .. }) if drafts == ["c_1"]
        ));
        assert!(matches!(
            said(r#"{"type":"cancel","id":3}"#),
            Ok(ClientFrame::Cancel { id: 3 })
        ));
        assert!(matches!(said(r#"{"type":"ping"}"#), Ok(ClientFrame::Ping)));
        assert!(said(r#"{"ask":3,"get":"/api/a"}"#).is_err());
    }

    #[test]
    fn an_event_frame_is_what_the_frame_type_says() {
        let written = event_frame("review:abc", "e.1", r#"{"type":"config"}"#);
        let typed = ServerFrame::Event {
            topic: "review:abc".into(),
            cursor: "e.1".into(),
            event: serde_json::json!({"type": "config"}),
        };
        assert_eq!(
            serde_json::from_str::<Value>(&written).unwrap(),
            serde_json::to_value(&typed).unwrap()
        );
    }

    #[test]
    fn a_refusal_is_a_problem_frame() {
        let frame = ServerFrame::Problem {
            id: 7,
            problem: fail(404, "none").problem(),
        };
        let json = serde_json::to_value(&frame).unwrap();
        assert_eq!(json["type"], "problem");
        assert_eq!(json["id"], 7);
        assert_eq!(json["problem"]["code"], "not_found");
        assert_eq!(
            serde_json::to_value(ServerFrame::Subscribed {
                topic: "nit".into(),
                resumed: false
            })
            .unwrap(),
            serde_json::json!({"type": "subscribed", "topic": "nit", "resumed": false})
        );
    }
}
