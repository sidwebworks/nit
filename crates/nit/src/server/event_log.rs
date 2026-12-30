//! The review's live events, numbered and the latest kept, so a page that lost its connection
//! hears what it missed when it subscribes again with the last cursor it heard
//! (`plans/http-api-v1.md`, `review:{id}`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;

use nit_app::sync::lock;

/// How many events are kept to resume from.
const KEPT: usize = 512;

/// An event as it was told: its number, and its JSON.
pub type Told = (u64, Arc<str>);

struct Inner {
    /// Changes when events were lost (the log fell behind): a cursor from before can't resume.
    epoch: String,
    next: u64,
    kept: VecDeque<Told>,
}

/// The events of one review, as told.
pub struct EventLog {
    inner: Mutex<Inner>,
    told: broadcast::Sender<Told>,
}

impl EventLog {
    /// A log of what `live` says from now on.
    #[must_use]
    pub fn follow(live: &broadcast::Sender<String>) -> Arc<Self> {
        let log = Arc::new(Self {
            inner: Mutex::new(Inner {
                epoch: nit_app::id::new_id(),
                next: 1,
                kept: VecDeque::new(),
            }),
            told: broadcast::channel(KEPT).0,
        });
        let mut heard = live.subscribe();
        let keeping = Arc::clone(&log);
        // Outside a runtime (a test that builds a review by hand) nothing is told anyway.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                loop {
                    match heard.recv().await {
                        Ok(event) => keeping.push(&event),
                        Err(broadcast::error::RecvError::Lagged(_)) => keeping.lost(),
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
            });
        }
        log
    }

    fn push(&self, line: &str) {
        let mut inner = lock(&self.inner);
        let seq = inner.next;
        inner.next += 1;
        let told: Told = (seq, Arc::from(line));
        if inner.kept.len() == KEPT {
            inner.kept.pop_front();
        }
        inner.kept.push_back(told.clone());
        // Sent while the log is held, so a subscriber reading the kept events and then
        // listening neither misses one nor hears one twice.
        let _ = self.told.send(told);
    }

    /// Events were lost before they reached the log: no cursor from before resumes.
    fn lost(&self) {
        let mut inner = lock(&self.inner);
        inner.epoch = nit_app::id::new_id();
        inner.kept.clear();
    }

    /// The cursor of event `seq`, as the page sends it back.
    #[must_use]
    pub fn cursor(&self, seq: u64) -> String {
        format!("{}.{seq}", lock(&self.inner).epoch)
    }

    /// What comes after `after` (a cursor this log gave), a receiver for what comes next, and the
    /// cursor of the latest event told before it. The events are `None` when `after` can't be
    /// resumed from: none was given, it is from an earlier log or epoch, or its events are no
    /// longer kept.
    #[must_use]
    pub fn resume(&self, after: Option<&str>) -> Resumed {
        let inner = lock(&self.inner);
        let latest = format!("{}.{}", inner.epoch, inner.next - 1);
        let receiver = self.told.subscribe();
        let seq = after
            .and_then(|a| a.split_once('.'))
            .filter(|(epoch, _)| *epoch == inner.epoch)
            .and_then(|(_, seq)| seq.parse::<u64>().ok());
        let oldest = inner.kept.front().map_or(inner.next, |(seq, _)| *seq);
        let missed = seq
            .filter(|&seq| seq + 1 >= oldest && seq < inner.next)
            .map(|seq| {
                inner
                    .kept
                    .iter()
                    .filter(|(s, _)| *s > seq)
                    .cloned()
                    .collect()
            });
        (missed, receiver, latest)
    }
}

/// What [`EventLog::resume`] answers: the events missed, what comes next, the latest cursor.
pub type Resumed = (Option<Vec<Told>>, broadcast::Receiver<Told>, String);

#[cfg(test)]
mod tests {
    use super::*;

    fn log() -> (broadcast::Sender<String>, Arc<EventLog>) {
        let live = broadcast::channel(16).0;
        let log = EventLog::follow(&live);
        (live, log)
    }

    fn lines(told: &[Told]) -> Vec<&str> {
        told.iter().map(|(_, l)| &**l).collect()
    }

    #[test]
    fn a_cursor_resumes_after_its_event() {
        let (_live, log) = log();
        log.push("a");
        log.push("b");
        log.push("c");
        let after_a = log.cursor(1);
        let (missed, _, latest) = log.resume(Some(&after_a));
        assert_eq!(lines(&missed.unwrap()), ["b", "c"]);
        assert_eq!(latest, log.cursor(3));
        let (none_missed, _, _) = log.resume(Some(&latest));
        assert_eq!(none_missed.unwrap(), []);
    }

    #[test]
    fn a_cursor_that_cant_resume_says_so() {
        let (_live, log) = log();
        log.push("a");
        assert!(log.resume(None).0.is_none());
        assert!(log.resume(Some("other.1")).0.is_none());
        assert!(log.resume(Some("garbage")).0.is_none());
        // From the future: not this log's.
        assert!(log.resume(Some(&log.cursor(9))).0.is_none());
        let before = log.cursor(1);
        log.lost();
        assert!(log.resume(Some(&before)).0.is_none());
    }

    #[test]
    fn events_no_longer_kept_cant_be_resumed() {
        let (_live, log) = log();
        for i in 0..KEPT + 2 {
            log.push(&i.to_string());
        }
        assert!(log.resume(Some(&log.cursor(1))).0.is_none());
        let (missed, _, _) = log.resume(Some(&log.cursor(2)));
        assert_eq!(missed.unwrap().len(), KEPT);
    }

    #[tokio::test]
    async fn what_live_says_is_logged_and_told() {
        let (live, log) = log();
        let (_, mut next, _) = log.resume(None);
        live.send("{\"type\":\"config\"}".into()).unwrap();
        let (number, event) = next.recv().await.unwrap();
        assert_eq!((number, &*event), (1, "{\"type\":\"config\"}"));
    }
}
