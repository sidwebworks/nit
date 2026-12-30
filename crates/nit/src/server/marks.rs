//! Your viewed marks kept the same in nit and on the pull request, where only you see them.
//!
//! Each file has three answers: what nit has, what GitHub has, and what both had when they last
//! agreed. The one that differs from the last is the one you changed, and the other follows it. A
//! file takes part only while its text here is the pull request's: a mark on an edit that isn't
//! pushed, or on a commit that isn't pulled, is about another version of the file.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::review::{seen_hash, viewed_now};
use super::state::{AppState, Shared};
use nit_app::conf::file::ConfigFile;
use nit_app::sync::lock;
use nit_app::term;
use nit_app::types::LiveEvent;
use nit_code::patch::FileDiffs;
use nit_plugins::forge;
use nit_repo::git;
use nit_repo::github::post::{Mark, Marks, MarksError, MARKS_AT_ONCE};

/// Marks made together are sent together.
const TOGETHER: Duration = Duration::from_secs(1);
/// After a failure nit waits this long, then twice as long each time, up to `MOST`.
const FIRST_WAIT: Duration = Duration::from_mins(1);
const MOST: Duration = Duration::from_mins(5);
/// GitHub's marks are read again when a page is shown, at most this often for each hundred files
/// (one call each).
const READ_EVERY: Duration = Duration::from_secs(10);
/// How long GitHub may still answer with what a mark was before nit set it.
const SETTLES: Duration = Duration::from_secs(30);

/// What keeps one review's marks the same; a review has one.
#[derive(Default)]
pub struct Sync {
    /// A pass is on its way.
    due: AtomicBool,
    /// The next pass reads GitHub's marks again.
    afresh: AtomicBool,
    /// No pass before this: the last failed.
    not_before: Mutex<Option<Instant>>,
    /// Held for a whole pass, so one runs at a time.
    known: tokio::sync::Mutex<Known>,
}

#[derive(Default)]
struct Known {
    marks: Option<Marks>,
    read: Option<Instant>,
    /// The marks nit set on GitHub lately, each with when.
    sent: HashMap<String, (bool, Instant)>,
    failures: u32,
    /// The failure said last: the same one isn't said again until a pass succeeds.
    said: Option<String>,
}

/// What nit and GitHub both had for each file when they last agreed, kept with the review. It is of
/// one pull request and one account.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Agreed {
    pr: String,
    viewer: String,
    files: BTreeMap<String, bool>,
}

impl Agreed {
    fn key(s: &AppState) -> String {
        format!("marks:{}", s.review)
    }

    fn load(s: &AppState, marks: &Marks) -> Self {
        serde_json::from_value::<Self>(s.store.setting(&Self::key(s)))
            .ok()
            .filter(|a| a.pr == marks.pr && a.viewer == marks.viewer)
            .unwrap_or_else(|| Self {
                pr: marks.pr.clone(),
                viewer: marks.viewer.clone(),
                files: BTreeMap::new(),
            })
    }

    fn save(&self, s: &AppState) {
        // Not saved: the next pass works the same things out again.
        if let Err(e) = s.store.set_setting(&Self::key(s), &json!(self)) {
            term::error(&anyhow::anyhow!("viewed marks couldn't be saved: {e}"));
        }
    }
}

/// What nit has for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Here {
    Viewed,
    Unviewed,
    /// Viewed, and changed since.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Both have it so.
    Agree(bool),
    /// GitHub is to have it so.
    Send(bool),
    /// nit is to have it so.
    Take(bool),
    /// Left as both have it.
    Leave,
}

/// What to do with one file; `last` is what both had when they last agreed, if they ever did.
fn step(here: Here, there: Mark, last: Option<bool>) -> Step {
    match (here, there) {
        (Here::Viewed, Mark::Viewed) => Step::Agree(true),
        // Unmarked on GitHub.
        (Here::Viewed, Mark::Unviewed) if last == Some(true) => Step::Take(false),
        // Marked here. Or GitHub saw the file change where its own change is the same (a rebase).
        (Here::Viewed, Mark::Unviewed | Mark::Dismissed) => Step::Send(true),
        // Marked on GitHub after it changed. Any other time GitHub's mark may be of what it was
        // before, and what changed since is what you haven't seen.
        (Here::Changed, Mark::Viewed) if last == Some(false) => Step::Take(true),
        (Here::Changed, Mark::Viewed) => Step::Leave,
        // Unmarked here.
        (Here::Unviewed, Mark::Viewed) if last == Some(true) => Step::Send(false),
        (Here::Unviewed, Mark::Viewed) => Step::Take(true),
        (Here::Changed | Here::Unviewed, Mark::Unviewed | Mark::Dismissed) => Step::Agree(false),
    }
}

/// A pass over the review's marks soon. `afresh`: you may have marked files on GitHub since the
/// last one.
pub fn sync(s: &Shared, afresh: bool) {
    if !on() {
        return;
    }
    s.marks.afresh.fetch_or(afresh, Ordering::SeqCst);
    if s.marks.due.swap(true, Ordering::SeqCst) {
        return;
    }
    let wait = lock(&s.marks.not_before).map_or(TOGETHER, |at| {
        at.saturating_duration_since(Instant::now()).max(TOGETHER)
    });
    let review = Arc::downgrade(s);
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        if let Some(s) = review.upgrade() {
            run(&s).await;
        }
    });
}

fn on() -> bool {
    ConfigFile::shared().get().config.github.sync_viewed
}

async fn run(s: &Shared) {
    let mut known = s.marks.known.lock().await;
    // From here a new mark asks for another pass.
    s.marks.due.store(false, Ordering::SeqCst);
    if !on() {
        return;
    }
    let afresh = s.marks.afresh.swap(false, Ordering::SeqCst);
    let Err(e) = pass(s, &mut known, afresh).await else {
        known.failures = 0;
        known.said = None;
        *lock(&s.marks.not_before) = None;
        return;
    };
    // What GitHub took of a call that failed isn't known: read it again.
    known.marks = None;
    let wait = FIRST_WAIT
        .saturating_mul(1 << known.failures.min(8))
        .min(MOST);
    known.failures += 1;
    *lock(&s.marks.not_before) = Some(Instant::now() + wait);
    if known.said.as_ref() != Some(&e.message) {
        let reason = e.message.clone();
        term::log(
            &format!(
                "{} viewed files aren't in step with GitHub: {reason}",
                term::color::yellow("!")
            ),
            &[],
        );
        if e.refused {
            s.publish(&LiveEvent::ViewedRefused { reason });
        }
        known.said = Some(e.message);
    }
    drop(known);
    // Hidden, the next look is when a page is shown.
    if s.watched.visible.load(Ordering::SeqCst) > 0 {
        sync(s, afresh);
    }
}

/// Whether `marks` are of the pull request, the commit and the base GitHub has now, as far as nit
/// knows.
async fn current(s: &AppState, marks: &Marks) -> bool {
    let state = s.github.current(false).await;
    state.ready().is_some_and(|r| {
        r.pr.id == marks.pr && r.pr.head_sha == marks.head && r.pr.merge_base == marks.merge_base
    })
}

/// Reads GitHub's marks, unless those known will do.
async fn read(s: &AppState, known: &mut Known, afresh: bool) -> Result<(), MarksError> {
    let read_again = match &known.marks {
        None => true,
        Some(marks) => {
            let calls = u32::try_from(marks.files.len() / 100 + 1).unwrap_or(u32::MAX);
            let every = READ_EVERY.saturating_mul(calls);
            (afresh && known.read.is_none_or(|at| at.elapsed() >= every))
                || !current(s, marks).await
        }
    };
    if !read_again {
        return Ok(());
    }
    known.marks = read_marks(s).await?;
    known.read = Some(Instant::now());
    known.sent.retain(|_, (_, at)| at.elapsed() < SETTLES);
    for (path, (viewed, _)) in &known.sent {
        if let Some(mark) = known.marks.as_mut().and_then(|m| m.files.get_mut(path)) {
            *mark = mark_of(*viewed);
        }
    }
    Ok(())
}

async fn pass(s: &Shared, known: &mut Known, afresh: bool) -> Result<(), MarksError> {
    read(s, known, afresh).await?;
    let Some(marks) = &mut known.marks else {
        return Ok(()); // no sign-in, or no pull request
    };
    // Compared with something else, the files show another change than the pull request's.
    if marks.merge_base.as_deref() != Some(&*s.merge_base()) {
        return Ok(());
    }
    let files = s.files(false).await;
    let patch = files.whole().await;
    // The pull request's commit isn't here yet: nothing here is its version.
    let Some(unlike) = git::unlike(&s.root, &marks.head).await else {
        return Ok(());
    };
    let parts = FileDiffs::new(&patch);
    // As the page last showed it, when that was this patch.
    let shown = s
        .sorted
        .shown_of(&files, &patch)
        .unwrap_or_else(|| Arc::clone(&patch));
    let mut agreed = Agreed::load(s, marks);
    let before = agreed.clone();
    let steps = |marks: &Marks, agreed: &Agreed| -> Vec<(String, Step)> {
        let (viewed, changed) = viewed_now(s, &patch, &shown);
        let viewed: HashSet<String> = viewed.into_iter().collect();
        let changed: HashSet<String> = changed.into_iter().collect();
        marks
            .files
            .iter()
            .filter(|(path, _)| !unlike.contains(*path) && !parts.of(path).is_empty())
            .map(|(path, there)| {
                let here = if viewed.contains(path) {
                    Here::Viewed
                } else if changed.contains(path) {
                    Here::Changed
                } else {
                    Here::Unviewed
                };
                let last = agreed.files.get(path).copied();
                (path.clone(), step(here, *there, last))
            })
            .collect()
    };

    // The text of each file to be marked here, kept as for one marked on the page. Reading takes a
    // moment, so the steps are worked out again after it: a file marked meanwhile has another.
    let mut texts: HashMap<String, Option<String>> = HashMap::new();
    for (path, step) in steps(marks, &agreed) {
        if step == Step::Take(true) {
            let text = git::read_working(&s.root, &path).await;
            texts.insert(path, text.filter(|t| t.len() <= 2_000_000));
        }
    }
    let mut send: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut taken: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    for (path, step) in steps(marks, &agreed) {
        match step {
            Step::Agree(viewed) => {
                agreed.files.insert(path, viewed);
            }
            Step::Send(viewed) => send[usize::from(viewed)].push(path),
            Step::Take(viewed) => {
                let text = texts.remove(&path);
                if viewed && text.is_none() {
                    continue; // the next pass reads it
                }
                let hash = viewed.then(|| seen_hash(&path, parts.of(&path)));
                let text = text.flatten();
                match s
                    .store
                    .set_viewed(&path, viewed, hash.as_deref(), text.as_deref())
                {
                    Ok(()) => {
                        agreed.files.insert(path.clone(), viewed);
                        taken[usize::from(viewed)].push(path);
                    }
                    Err(e) => term::error(&anyhow::anyhow!("a viewed mark wasn't saved: {e}")),
                }
            }
            Step::Leave => {}
        }
    }
    if agreed != before {
        agreed.save(s);
    }
    for (viewed, paths) in [false, true].into_iter().zip(taken) {
        if !paths.is_empty() {
            s.publish(&LiveEvent::Viewed { paths, viewed });
        }
    }
    for (viewed, paths) in [false, true].into_iter().zip(send) {
        for paths in paths.chunks(MARKS_AT_ONCE) {
            set_marks(s, &marks.pr, paths, viewed).await?;
            for path in paths {
                agreed.files.insert(path.clone(), viewed);
                marks.files.insert(path.clone(), mark_of(viewed));
                known.sent.insert(path.clone(), (viewed, Instant::now()));
            }
            agreed.save(s);
        }
    }
    Ok(())
}

/// What the forge has marked viewed for each file of the pull request, through its plugin, with
/// the old GitHub path as a fallback until every forge implements it.
async fn read_marks(s: &AppState) -> Result<Option<Marks>, MarksError> {
    let state = s.github.current(false).await;
    let Some(ready) = state.ready() else {
        return s.github.marks().await;
    };
    let Some(remote) = git::origin(&s.root).await else {
        return s.github.marks().await;
    };
    let context = Arc::new(super::plugins::review_context(s).await);
    let input = forge::ReadViewedMarksInput {
        action: forge::Read,
        owner: remote.owner,
        name: remote.name,
        number: ready.pr.number,
        pr: ready.pr.id.clone(),
        viewer: ready.viewer.clone(),
    };
    match s
        .plugins
        .forge::<forge::ReadViewedMarks>(&remote.host, &input, context)
        .await
    {
        Ok(read) => {
            let files = read
                .files
                .into_iter()
                .map(|(path, state)| {
                    let mark = match state {
                        forge::ViewedState::Viewed => Mark::Viewed,
                        forge::ViewedState::Dismissed => Mark::Dismissed,
                        forge::ViewedState::Unviewed => Mark::Unviewed,
                    };
                    (path, mark)
                })
                .collect::<BTreeMap<_, _>>();
            Ok(Some(Marks {
                pr: ready.pr.id.clone(),
                viewer: ready.viewer.clone(),
                head: read
                    .head
                    .filter(|h| !h.is_empty())
                    .unwrap_or_else(|| ready.pr.head_sha.clone()),
                merge_base: ready.pr.merge_base.clone(),
                files,
            }))
        }
        Err(e) if super::plugins::use_own(&e) => s.github.marks().await,
        Err(e) => Err(marks_error(&e)),
    }
}

/// A plugin error as `MarksError`: refused when the forge said no to the sign-in, the same the
/// next time; otherwise it wasn't reached, or asked nit to slow down.
fn marks_error(e: &nit_plugins::ForgeError) -> MarksError {
    use nit_app::types::PluginFaultKind as K;
    let refused = matches!(
        e,
        nit_plugins::ForgeError::Fault(f) if matches!(f.kind, K::SignedOut | K::Forbidden | K::NotFound)
    );
    MarksError {
        message: e.to_string(),
        refused,
    }
}

/// Marks `paths` viewed or not on the forge, through its plugin, with the old GitHub path as a
/// fallback until every forge implements it.
async fn set_marks(
    s: &AppState,
    pr: &str,
    paths: &[String],
    viewed: bool,
) -> Result<(), MarksError> {
    let host = git::origin(&s.root)
        .await
        .map_or_else(|| "github.com".to_string(), |remote| remote.host);
    let context = Arc::new(super::plugins::review_context(s).await);
    let input = forge::SetViewedMarksInput {
        action: forge::Set,
        pr: pr.to_owned(),
        paths: paths.to_vec(),
        viewed,
    };
    match s
        .plugins
        .forge::<forge::SetViewedMarks>(&host, &input, context)
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if super::plugins::use_own(&e) => s.github.set_marks(pr, paths, viewed).await,
        Err(e) => Err(marks_error(&e)),
    }
}

fn mark_of(viewed: bool) -> Mark {
    if viewed {
        Mark::Viewed
    } else {
        Mark::Unviewed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_you_changed_since_both_agreed_is_the_one_followed() {
        use Here::{Changed, Unviewed};
        use Mark::{Dismissed, Unviewed as Off, Viewed as On};
        let viewed = Here::Viewed;
        // Never in step before: a mark on either side is one you made.
        assert_eq!(step(viewed, Off, None), Step::Send(true));
        assert_eq!(step(Unviewed, On, None), Step::Take(true));
        // Marked, then changed on one side.
        assert_eq!(step(viewed, Off, Some(true)), Step::Take(false));
        assert_eq!(step(Unviewed, On, Some(true)), Step::Send(false));
        assert_eq!(step(viewed, Off, Some(false)), Step::Send(true));
        assert_eq!(step(Unviewed, On, Some(false)), Step::Take(true));
        for last in [None, Some(false), Some(true)] {
            assert_eq!(step(viewed, On, last), Step::Agree(true));
            assert_eq!(step(Unviewed, Off, last), Step::Agree(false));
            // A push moved the file on: neither has seen it, and neither mark is brought back.
            assert_eq!(step(Changed, Dismissed, last), Step::Agree(false));
            assert_eq!(step(Changed, Off, last), Step::Agree(false));
            assert_eq!(step(Unviewed, Dismissed, last), Step::Agree(false));
            // A rebase: the file moved on at GitHub, its own change is the one you saw.
            assert_eq!(step(viewed, Dismissed, last), Step::Send(true));
        }
    }

    #[test]
    fn what_changed_since_you_viewed_it_is_hidden_only_by_a_mark_made_after() {
        assert_eq!(
            step(Here::Changed, Mark::Viewed, Some(true)),
            Step::Leave,
            "GitHub's mark may be of the file before the push"
        );
        assert_eq!(step(Here::Changed, Mark::Viewed, None), Step::Leave);
        assert_eq!(
            step(Here::Changed, Mark::Viewed, Some(false)),
            Step::Take(true),
            "GitHub had none for it, so this one is new"
        );
    }
}
