//! Your coding agent working through your comments (`nit mcp`'s `comments` and `reply`), and the
//! page's side of it: `/api/drafts/{id}/reply`, `/api/drafts/{id}/changes` and `/api/desk`.
//!
//! A comment is the agent's while it waits on it ([`Draft::for_agent`]), once you are done writing
//! it: pages save as you type, and say which ones are open ([`Writing`]). Its answer is kept under
//! the comment with the files it changed since it took the comments, or since its last answer:
//! snapshots taken then and as it answers (the same shadow repo as nit's own AI). With nothing
//! left to work on it is credited with nothing, so what you edit between its rounds is yours.
//! What you edit while it works counts as its own: nit can't tell the two apart.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::api::{fail, internal, ok, ApiResult};
use super::state::{AppState, Shared};
use nit_app::sync::lock;
use nit_app::types::{now_ms, Draft, LiveEvent, Reply};

/// How long `comments` waits for one when none is open: well inside an agent's patience with a
/// tool, and the bridge tells it the call is still going every few seconds.
const WAIT: Duration = Duration::from_mins(5);
/// How often a wait looks again. Your comments are saved from the page; a second is soon enough.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long a comment being written is held for a page that went: one that only lost its
/// connection is back well before, and says again what it has open.
const BACK_WITHIN: Duration = Duration::from_secs(10);

/// The agent's place in one review. Gone when nit restarts, as the agent's connection is.
#[derive(Default)]
pub struct Desk {
    /// The checkout when the agent took its comments, or last answered one: its next answer's
    /// changes are from here. None while it has none to work on.
    since: Option<String>,
    /// Comments it took and hasn't answered.
    working: BTreeSet<String>,
    /// `comments` calls waiting for one now.
    waiting: usize,
    /// The comments you are still writing: not the agent's yet.
    pub(crate) writing: Writing,
}

/// The comments being written, by the page they are open in.
#[derive(Default)]
pub(crate) struct Writing {
    by_page: HashMap<u64, Open>,
    pages: u64,
}

struct Open {
    ids: Vec<String>,
    /// When its page went, if it did.
    left: Option<Instant>,
}

impl Writing {
    /// A number for a page that connected, to say what it has open under.
    pub(crate) fn page(&mut self) -> u64 {
        self.pages += 1;
        self.pages
    }

    /// All that `page` has open now, or closed with its last words not saved yet.
    pub(crate) fn says(&mut self, page: u64, ids: Vec<String>) {
        self.by_page.remove(&page);
        if !ids.is_empty() {
            self.by_page.insert(page, Open { ids, left: None });
        }
    }

    /// `page` closed, or lost its connection.
    pub(crate) fn left(&mut self, page: u64, now: Instant) {
        self.by_page.retain(|_, open| open.holds(now));
        if let Some(open) = self.by_page.get_mut(&page) {
            open.left = Some(now);
        }
    }

    fn has(&self, id: &str, now: Instant) -> bool {
        self.by_page
            .values()
            .any(|open| open.holds(now) && open.ids.iter().any(|i| i == id))
    }
}

impl Open {
    fn holds(&self, now: Instant) -> bool {
        self.left
            .is_none_or(|left| now.duration_since(left) < BACK_WITHIN)
    }
}

impl Desk {
    /// The page's news when a comment the agent was working on is gone, if it was one.
    fn forget(&mut self, id: &str) -> Option<LiveEvent> {
        let was = self.working.remove(id);
        self.rest();
        was.then(|| self.event())
    }

    /// The agent answered `id`, with the checkout at `after`.
    fn answered(&mut self, id: &str, after: String) -> LiveEvent {
        self.working.remove(id);
        self.since = Some(after);
        self.rest();
        self.event()
    }

    /// The agent took `found`. One it was on that you opened again to change stays its too.
    fn takes(&mut self, found: &[Draft], now: Instant) {
        let Self {
            working, writing, ..
        } = self;
        working.retain(|id| writing.has(id, now));
        working.extend(found.iter().map(|d| d.id.clone()));
    }

    /// With nothing left to work on, changes from here on aren't the agent's.
    fn rest(&mut self) {
        if self.working.is_empty() {
            self.since = None;
        }
    }

    fn now(&self) -> Now {
        Now {
            listening: self.waiting > 0 || !self.working.is_empty(),
            working: self.working.iter().cloned().collect(),
        }
    }

    fn event(&self) -> LiveEvent {
        self.now().into()
    }
}

/// Whether the agent is listening, and the comments it is on: `/api/desk`, and the page's news.
#[derive(Serialize)]
struct Now {
    listening: bool,
    working: Vec<String>,
}

impl From<Now> for LiveEvent {
    fn from(now: Now) -> Self {
        Self::Desk {
            listening: now.listening,
            working: now.working,
        }
    }
}

/// The open comments, oldest first, without those you are still writing.
fn open(s: &AppState) -> Result<Vec<Draft>, String> {
    let mut open = s.store.drafts().map_err(|e| e.to_string())?;
    let (desk, now) = (lock(&s.desk), Instant::now());
    open.retain(|d| d.for_agent() && !desk.writing.has(&d.id, now));
    open.sort_by_key(|d| d.created_at);
    Ok(open)
}

/// One `comments` call waiting: the page shows the agent listening until it ends, however it
/// ends (an answer, or the agent gone mid-wait, which drops the call).
struct Waiting<'a>(&'a AppState);

impl<'a> Waiting<'a> {
    fn start(s: &'a AppState) -> Self {
        let event = {
            let mut desk = lock(&s.desk);
            desk.waiting += 1;
            desk.event()
        };
        s.publish(&event);
        Self(s)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let event = {
            let mut desk = lock(&self.0.desk);
            desk.waiting = desk.waiting.saturating_sub(1);
            desk.event()
        };
        self.0.publish(&event);
    }
}

impl AppState {
    /// `comments`: the open ones, taken by the agent; with `wait`, waits for one when none is.
    pub(super) async fn desk_comments(&self, wait: bool) -> Result<String, String> {
        if self.pr_review {
            return Ok(nit_ai::desk::NOT_HERE.into());
        }
        let mut found = open(self)?;
        if found.is_empty() && wait {
            let _waiting = Waiting::start(self);
            let until = Instant::now() + WAIT;
            while found.is_empty() && Instant::now() < until {
                tokio::time::sleep(LOOK_EVERY).await;
                found = open(self)?;
            }
        }
        if !found.is_empty() {
            // Changes before it took them aren't its: they are counted from now.
            let since = if lock(&self.desk).since.is_none() {
                Some(
                    self.agent
                        .snapshots()
                        .take()
                        .await
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            let event = {
                let mut desk = lock(&self.desk);
                if desk.since.is_none() {
                    desk.since = since;
                }
                desk.takes(&found, Instant::now());
                desk.event()
            };
            self.publish(&event);
        }
        Ok(nit_ai::desk::brief(&found))
    }

    /// A comment gone (resolved, or its suggestion applied) is no longer the agent's to work on.
    pub(super) fn desk_forget(&self, id: &str) {
        let event = lock(&self.desk).forget(id);
        if let Some(event) = event {
            self.publish(&event);
        }
    }

    /// The files your coding agent changed in the comment it is on, or none: it is on none, or
    /// what it changed can't be read, and the change is then nobody's in particular.
    pub(crate) async fn desk_files(&self) -> Vec<String> {
        let Some(since) = lock(&self.desk).since.clone() else {
            return Vec::new();
        };
        let snapshots = self.agent.snapshots();
        let found = async { snapshots.changed(&since, &snapshots.take().await?).await };
        let files = found.await.unwrap_or_default();
        files.into_iter().map(|f| f.path).collect()
    }

    /// `reply`: the agent's answer under comment `id`, with what it changed since its last one.
    pub(super) async fn desk_reply(&self, id: &str, body: &str) -> Result<String, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("reply: say what you did, or what you need to know.".into());
        }
        let mut d = self
            .store
            .draft(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!("No comment {id} in this review: comments lists the open ones.")
            })?;
        if !d.for_agent() {
            return Err(format!(
                "{id} is answered already: wait for the reviewer (call comments)."
            ));
        }
        let after = self
            .agent
            .snapshots()
            .take()
            .await
            .map_err(|e| e.to_string())?;
        let before = lock(&self.desk).since.clone();
        let files = match &before {
            Some(before) => self
                .agent
                .snapshots()
                .changed(before, &after)
                .await
                .map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        d.replies.push(Reply {
            from: "agent".into(),
            body: body.to_owned(),
            at: now_ms(),
            files,
            before,
            after: Some(after.clone()),
        });
        d.updated_at = now_ms();
        self.store.save_draft(&d).map_err(|e| e.to_string())?;
        let event = lock(&self.desk).answered(id, after);
        self.publish(&LiveEvent::Drafts { drafts: vec![d] });
        self.publish(&event);
        let left = open(self)?.len();
        Ok(nit_ai::desk::replied(left))
    }
}

/// `/api/desk`: whether the agent is listening, and the comments it is on.
pub(super) async fn state(State(s): State<Shared>) -> ApiResult {
    let now = lock(&s.desk).now();
    ok(now)
}

/// `/api/drafts/{id}/reply`: your answer to the agent, which gives the comment back to it.
pub(super) async fn reply(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Value>,
) -> ApiResult {
    let text = body["body"].as_str().map_or("", str::trim);
    if text.is_empty() {
        return Err(fail(400, "an empty reply"));
    }
    let mut d = s.draft_or_404(&id)?;
    d.replies.push(Reply {
        from: "you".into(),
        body: text.to_owned(),
        at: now_ms(),
        files: Vec::new(),
        before: None,
        after: None,
    });
    d.updated_at = now_ms();
    s.store.save_draft(&d).map_err(internal)?;
    s.publish(&LiveEvent::Drafts {
        drafts: vec![d.clone()],
    });
    ok(d)
}

#[derive(Deserialize)]
pub(super) struct ChangesQuery {
    /// Which of the comment's replies, counted from 0.
    at: usize,
}

/// `/api/drafts/{id}/changes?at=N`: what the agent changed for its reply N, as a patch.
pub(super) async fn changes(
    State(s): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ChangesQuery>,
) -> ApiResult {
    let d = s.draft_or_404(&id)?;
    let (Some(before), Some(after)) = d
        .replies
        .get(q.at)
        .map_or((None, None), |r| (r.before.clone(), r.after.clone()))
    else {
        return Err(fail(404, "no changes kept for that reply"));
    };
    let patch = s
        .agent
        .snapshots()
        .diff(&before, &after)
        .await
        .map_err(internal)?;
    Ok(([(header::CONTENT_TYPE, "text/plain")], patch).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_listens_while_it_waits_or_works() {
        let mut desk = Desk::default();
        assert_eq!(
            desk.event(),
            LiveEvent::Desk {
                listening: false,
                working: Vec::new()
            }
        );
        desk.waiting = 1;
        assert!(matches!(
            desk.event(),
            LiveEvent::Desk {
                listening: true,
                ..
            }
        ));
        desk.waiting = 0;
        desk.working.insert("c_1".into());
        assert!(
            matches!(desk.event(), LiveEvent::Desk { listening: true, ref working } if working == &["c_1"])
        );
        // Resolved mid-work: no longer listening on its account.
        assert_eq!(desk.forget("c_2"), None);
        assert_eq!(
            desk.forget("c_1"),
            Some(LiveEvent::Desk {
                listening: false,
                working: Vec::new()
            })
        );
    }

    #[test]
    fn what_you_edit_between_the_agents_rounds_is_not_its_change() {
        let mut desk = Desk {
            since: Some("t0".into()),
            working: ["c_1".to_owned(), "c_2".to_owned()].into(),
            ..Desk::default()
        };
        // One left: its changes are from the answer before.
        desk.answered("c_1", "t1".into());
        assert_eq!(desk.since.as_deref(), Some("t1"));
        // None left: the next comments it takes start again from the checkout as it is then.
        desk.answered("c_2", "t2".into());
        assert_eq!(desk.since, None);
        // The same when you resolve the last one it was on.
        desk.since = Some("t3".into());
        desk.working.insert("c_3".into());
        desk.forget("c_3");
        assert_eq!(desk.since, None);
    }

    #[test]
    fn a_comment_is_held_while_a_page_has_it_open() {
        let mut writing = Writing::default();
        let now = Instant::now();
        let (one, other) = (writing.page(), writing.page());
        writing.says(one, vec!["c_1".into()]);
        writing.says(other, vec!["c_1".into(), "c_2".into()]);
        assert!(writing.has("c_1", now) && writing.has("c_2", now));
        assert!(!writing.has("c_3", now));
        // Closed in one page, it is still open in the other.
        writing.says(one, Vec::new());
        assert!(writing.has("c_1", now));
        writing.says(other, vec!["c_2".into()]);
        assert!(!writing.has("c_1", now) && writing.has("c_2", now));
    }

    #[test]
    fn a_page_that_lost_its_connection_has_a_moment_to_come_back() {
        let mut writing = Writing::default();
        let now = Instant::now();
        let page = writing.page();
        writing.says(page, vec!["c_1".into()]);
        writing.left(page, now);
        assert!(writing.has("c_1", now + BACK_WITHIN / 2));
        // Gone for good, it holds nothing back.
        assert!(!writing.has("c_1", now + BACK_WITHIN));
        let back = writing.page();
        writing.says(back, vec!["c_1".into()]);
        assert!(writing.has("c_1", now + BACK_WITHIN * 2));
    }

    #[test]
    fn a_comment_the_agent_is_on_stays_its_when_you_open_it_again() {
        let mut desk = Desk {
            working: ["c_1".to_owned(), "c_2".to_owned()].into(),
            ..Desk::default()
        };
        let page = desk.writing.page();
        desk.writing.says(page, vec!["c_1".into()]);
        desk.takes(&[], Instant::now());
        assert_eq!(desk.working, ["c_1".to_owned()].into());
    }
}
