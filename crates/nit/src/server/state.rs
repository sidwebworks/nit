//! What every request about one review reads: where it is, its store, its patch and its pages.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::servers::Servers;
use nit_ai::coreview::locate_lines;
use nit_ai::jobs::Agent;
use nit_app::conf::{self, ConfigFile};
use nit_app::store::Store;
use nit_app::sync::lock;
use nit_app::types::{AskThread, Draft, LiveEvent, Side};
use nit_code::navigate::Navigator;
use nit_repo::{git, github};

/// How long a patch serves without asking whether the tree changed.
const FRESH: Duration = Duration::from_secs(2);
/// How long a patch serves while the watcher has seen no change. Not for ever: a tracked file
/// that `.gitignore` names sends no event that counts.
const UNCHANGED: Duration = Duration::from_secs(30);

/// A patch, when it was read, and how many changes the tree had seen by then.
struct Kept {
    at: Instant,
    change: u64,
    text: Arc<String>,
}

/// Whether a patch read `age` ago is still the patch; `unchanged` when a watcher has seen nothing
/// change since.
fn serves(age: Duration, unchanged: bool) -> bool {
    age < FRESH || (unchanged && age < UNCHANGED)
}

/// The lock is held while git reads the patch, so one read serves every request waiting for it.
type KeptPatch = tokio::sync::Mutex<Option<Kept>>;

/// What the watcher has seen of the working tree (`watch.rs`): a patch read since the last
/// change is still the patch.
pub struct Tree {
    /// Counted from when nit started watching, in milliseconds since 1970: a page left open over
    /// a restart compares counts from both, and the later one is the larger.
    changes: AtomicU64,
    watched: AtomicBool,
    /// A watcher is being set up, and hasn't said yet whether it watches.
    starting: tokio::sync::watch::Sender<bool>,
}

/// The longest a read waits for a watcher being set up (it takes a few milliseconds).
const WATCHER_START: Duration = Duration::from_secs(1);

impl Default for Tree {
    fn default() -> Self {
        Self {
            changes: AtomicU64::new(u64::try_from(nit_app::types::now_ms()).unwrap_or(0)),
            watched: AtomicBool::default(),
            starting: tokio::sync::watch::Sender::default(),
        }
    }
}

impl Tree {
    /// A file event that can change the patch arrived.
    pub fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }

    /// A watcher is being set up: reads wait for it, so the first patch read counts as watched
    /// and serves the loads after it. Dropped, the guard says the setup is over, watching or not.
    pub fn starting(self: &Arc<Self>) -> impl Drop + Send + 'static {
        struct Started(Arc<Tree>);
        impl Drop for Started {
            fn drop(&mut self) {
                self.0.starting.send_replace(false);
            }
        }
        self.starting.send_replace(true);
        Started(Arc::clone(self))
    }

    /// File events arrive from now on. What was read before may have missed a change.
    pub fn watching(&self) {
        self.changed();
        self.watched.store(true, Ordering::SeqCst);
        self.starting.send_replace(false);
    }

    async fn settled(&self) {
        let mut starting = self.starting.subscribe();
        let _ = tokio::time::timeout(WATCHER_START, starting.wait_for(|s| !s)).await;
    }
}

/// Everything a request about one review may need. The daemon holds one per open review.
pub struct AppState {
    /// The review's id, in its address: `/r/<id>/`.
    pub id: String,
    pub root: PathBuf,
    pub base: String,
    pub branch: String,
    /// `project:branch`: what the store and the reading guide are keyed by.
    pub review: String,
    pub store: Arc<Store>,
    pub nav: Navigator,
    /// Exact answers from the project's language server, when there is one; started on the
    /// first question about a file it serves.
    /// The language servers nit knows and those you declared, shared by a checkout's reviews. None
    /// answers until it is turned on for the repository ([`AppState::server_for`]).
    pub intel: Servers,
    /// The servers an agent's question started for this review, off for the repository
    /// (`intel::for_agent`): they answer like one turned on, until the review closes.
    pub agent_intel: Mutex<BTreeSet<String>>,
    pub github: github::GitHub,
    pub agent: Agent,
    /// What every open page hears, as JSON lines.
    pub live: broadcast::Sender<String>,
    pub port: OnceLock<u16>,
    /// The repository as config.toml names it in `[repo."…"]`: its origin, or its path.
    pub repo: OnceLock<String>,
    /// Set when nit stops serving (a restart): every live connection closes, so pages reconnect
    /// to whichever nit serves next.
    pub stopping: tokio::sync::watch::Sender<bool>,
    /// When a request last asked about this review, and how many pages are connected: what
    /// decides it is idle (`daemon::idle`).
    pub last_used: Mutex<Instant>,
    pub sockets: AtomicUsize,
    /// How many connected pages are visible: the pull request is polled only while one is.
    pub visible: AtomicUsize,
    /// The one poller of this review's pull request, while it runs (`watch.rs`).
    pub poller: Mutex<Option<tokio::task::AbortHandle>>,
    /// The pull request as a poller last saw it. Kept here, not by the poller: pollers come
    /// and go with the pages' visibility, and each goes on from what the last one saw.
    pub remote: tokio::sync::Mutex<nit_repo::poll::Watch>,
    /// The pull request's state as it was when nit last looked for what to notify you of
    /// (`watch.rs`): what the next look's is compared with.
    pub notified: Mutex<Option<serde_json::Value>>,
    /// Opened as a pull request in its own worktree: a moved head on GitHub is a change to the
    /// code under review. For a local branch it isn't, until it is pulled.
    pub pr_review: AtomicBool,
    /// The base is the origin's default branch, taken because the host wasn't asked which
    /// branch the pull request is against: the page says so.
    pub base_assumed: AtomicBool,
    /// HEAD when a page last loaded the review, the fingerprint of the patch the page last loaded, and the
    /// last change the pages were told of: what the working tree is compared with (`watch.rs`).
    pub opened_head: Mutex<String>,
    /// Definitions outside the checkout the language servers gave lately, by id: the only files
    /// outside it the page can have read (`/api/outside`), and only by id, never by path.
    pub outside: Mutex<Vec<(u64, nit_lsp::code_intel::Place)>>,
    pub served: Mutex<Option<String>>,
    pub told: Mutex<Option<nit_app::types::CodeChange>>,
    /// When nit last wrote a file in the tree itself, so its own events don't raise a marker.
    pub own_write: Mutex<Option<Instant>>,
    /// The patch's fingerprint when an AI pass started: once the pass is over, what it left
    /// counts as the page's if the page had this one (`watch.rs`).
    pub pass_from: Mutex<Option<String>>,
    /// Your coding agent's place in this review (`desk.rs`).
    pub desk: Mutex<super::desk::Desk>,
    /// Wakes the working-tree watcher: a page became visible.
    pub nudge: Arc<tokio::sync::Notify>,
    /// The working tree's changes, counted by the watcher.
    pub tree: Arc<Tree>,
    /// The patch as last read, with and without whitespace changes: `[plain, ignore_space]`.
    patches: [KeptPatch; 2],
    /// The last review's sorted files, for the next load of the same patch.
    pub sorted: Mutex<Option<Arc<super::review::Sorted>>>,
    sent_settings: Mutex<String>,
    /// Your viewed marks kept the same here and on the pull request.
    pub marks: super::marks::Sync,
    /// Held while the review's rating is worked out (`rating.rs`): one at a time.
    pub rating: tokio::sync::Mutex<()>,
}

/// The first of `servers` that would answer, else the first.
async fn first_usable(mut servers: Vec<Arc<nit_lsp::Lsp>>) -> Option<Arc<nit_lsp::Lsp>> {
    if servers.len() > 1 {
        for server in &servers {
            if server.usable().await {
                return Some(Arc::clone(server));
            }
        }
    }
    (!servers.is_empty()).then(|| servers.swap_remove(0))
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        id: String,
        intel: Servers,
        root: PathBuf,
        base: String,
        branch: String,
        review: String,
        store: Arc<Store>,
        nav: Navigator,
        github: github::GitHub,
        agent: Agent,
        live: broadcast::Sender<String>,
    ) -> Self {
        let state = Self {
            id,
            intel,
            agent_intel: Mutex::new(BTreeSet::new()),
            root,
            base,
            branch,
            review,
            store,
            nav,
            github,
            agent,
            live,
            port: OnceLock::new(),
            repo: OnceLock::new(),
            stopping: tokio::sync::watch::Sender::new(false),
            last_used: Mutex::new(Instant::now()),
            sockets: AtomicUsize::new(0),
            visible: AtomicUsize::new(0),
            poller: Mutex::new(None),
            remote: tokio::sync::Mutex::default(),
            notified: Mutex::new(None),
            pr_review: AtomicBool::new(false),
            base_assumed: AtomicBool::new(false),
            opened_head: Mutex::new(String::new()),
            outside: Mutex::new(Vec::new()),
            served: Mutex::new(None),
            told: Mutex::new(None),
            own_write: Mutex::new(None),
            pass_from: Mutex::new(None),
            desk: Mutex::default(),
            nudge: Arc::new(tokio::sync::Notify::new()),
            tree: Arc::default(),
            patches: [tokio::sync::Mutex::new(None), tokio::sync::Mutex::new(None)],
            sorted: Mutex::new(None),
            sent_settings: Mutex::new(String::new()),
            marks: super::marks::Sync::default(),
            rating: tokio::sync::Mutex::new(()),
        };
        *lock(&state.sent_settings) = state.settings_now().to_string();
        state
    }

    /// The review's patch; `ignore_space` is the one read with whitespace changes hidden. The page
    /// and navigation read it often, so one read serves until the watcher sees the tree change
    /// (for two seconds where there is no watcher). Requests that arrive while it is being read
    /// wait for that read instead of starting git again.
    pub async fn patch(&self, ignore_space: bool) -> Arc<String> {
        self.read_patch(ignore_space, false).await
    }

    /// The plain patch read from git now, whatever is kept: for the watcher, whose change may be
    /// a moment old. The next request is served this read.
    pub async fn patch_now(&self) -> Arc<String> {
        self.read_patch(false, true).await
    }

    async fn read_patch(&self, ignore_space: bool, now: bool) -> Arc<String> {
        self.tree.settled().await;
        let mut kept = self.patches[usize::from(ignore_space)].lock().await;
        // Counted before git runs: a change during the read makes the next request read again.
        let change = self.tree.changes.load(Ordering::SeqCst);
        if let Some(k) = kept.as_ref().filter(|_| !now) {
            let watched = self.tree.watched.load(Ordering::SeqCst);
            if serves(k.at.elapsed(), watched && k.change == change) {
                return Arc::clone(&k.text);
            }
        }
        let text = Arc::new(git::diff(&self.root, &self.merge_base(), ignore_space).await);
        *kept = Some(Kept {
            at: Instant::now(),
            change,
            text: Arc::clone(&text),
        });
        text
    }

    /// The commit the review is read against: its base's merge base with HEAD, as of the last load.
    #[must_use]
    pub fn merge_base(&self) -> Arc<str> {
        self.nav.merge_base()
    }

    /// Brings the review up to where its branch stands, before a page loads it: after its base
    /// was merged in, the old merge base would show the base's own files as this review's.
    /// Says how many changes to the tree it includes ([`Tree`]), or `None` when it can't follow:
    /// another branch is checked out, whose review is another one (Refresh opens it).
    pub async fn follow_branch(&self) -> Option<u64> {
        let change = self.tree.changes.load(Ordering::SeqCst);
        let (branch, now) = tokio::join!(
            git::current_branch(&self.root),
            crate::watch::where_it_stands(&self.root, &self.base),
        );
        let (head, merge_base) = now.filter(|_| branch == self.branch)?;
        if *merge_base != *self.merge_base() {
            self.nav.move_merge_base(&merge_base);
            // Waits for a read under way, which was against the old one.
            for kept in &self.patches {
                *kept.lock().await = None;
            }
        }
        *lock(&self.opened_head) = head;
        Some(change)
    }

    /// How many changes to the tree the watcher has seen.
    #[must_use]
    pub fn changes_seen(&self) -> u64 {
        self.tree.changes.load(Ordering::SeqCst)
    }

    /// The page has the patch with this fingerprint ([`crate::watch::patch_hash`]) now: changes
    /// in the working tree are counted from here.
    pub fn loaded(&self, fingerprint: String) {
        *lock(&self.served) = Some(fingerprint);
        *lock(&self.told) = None;
    }

    /// Runs a write of nit's own to the working tree (a resolve, an applied suggestion, an undo):
    /// its file events raise no marker, and the patch it leaves counts as the page's when the
    /// page had the one before it. Only a change nit didn't make marks the review out of date.
    pub async fn own_write<T>(&self, write: impl std::future::Future<Output = T>) -> T {
        let before = crate::watch::patch_hash(&self.patch_now().await);
        *lock(&self.own_write) = Some(Instant::now());
        let out = write.await;
        // Again from its end: the watcher must not look before what it left is recorded.
        *lock(&self.own_write) = Some(Instant::now());
        let after = crate::watch::patch_hash(&self.patch_now().await);
        crate::watch::seen_own_write(&mut lock(&self.served), &before, &after);
        out
    }

    pub fn publish(&self, event: &LiveEvent) {
        if let Ok(line) = serde_json::to_string(event) {
            // No page open is fine: nobody to tell.
            let _ = self.live.send(line);
        }
    }

    fn settings_now(&self) -> Value {
        let config = &ConfigFile::shared().get().config;
        json!({"prefs": conf::prefs(config), "theme": conf::theme(self.store.setting("theme"), config)})
    }

    /// Tells every page when the shared settings changed, here or in another nit.
    pub fn push_settings(&self) {
        let now = self.settings_now();
        let key = now.to_string();
        let mut sent = lock(&self.sent_settings);
        if *sent == key {
            return;
        }
        *sent = key;
        drop(sent);
        self.publish(&LiveEvent::Settings {
            prefs: serde_json::from_value(now["prefs"].clone()).unwrap_or_default(),
            theme: now["theme"].clone(),
        });
    }

    /// The repository's id: what the language servers turned on for it are kept under.
    fn project(&self) -> &str {
        self.review.split_once(':').map_or(&self.review, |(p, _)| p)
    }

    fn intel_key(&self) -> String {
        format!("intel:{}", self.project())
    }

    /// The language servers turned on for this repository, from config.toml's `[repo."…"]`.
    /// Every review starts in syntax mode: tree-sitter answers until the reviewer turns a server
    /// on, and the choice is kept.
    #[must_use]
    pub fn intel_on(&self) -> Vec<String> {
        self.repo
            .get()
            .and_then(|r| ConfigFile::shared().get().config.repo.get(r).cloned())
            .map_or_else(Vec::new, |r| r.language_servers)
    }

    /// The servers that answer for this review: those turned on for the repository, and those
    /// an agent's question started.
    #[must_use]
    pub fn intel_live(&self) -> Vec<String> {
        let mut on = self.intel_on();
        on.extend(lock(&self.agent_intel).iter().cloned());
        on
    }

    /// The config key for this repository's language servers.
    fn intel_config_key(&self) -> Option<String> {
        let repo = self.repo.get()?;
        Some(conf::dotted(&[
            "repo".into(),
            repo.clone(),
            "language-servers".into(),
        ]))
    }

    /// Moves this repository's language servers from nit's database into config.toml, once.
    pub fn migrate_intel(&self) {
        if let Some(repo) = self.repo.get() {
            conf::migrate_repo(ConfigFile::shared(), &self.store, &self.intel_key(), repo);
        }
    }

    /// Turns the language server `id` on or off for this repository; off stops it.
    ///
    /// # Errors
    /// When config.toml can't be written.
    pub async fn set_intel(&self, id: &str, on: bool) -> Result<(), String> {
        let mut enabled = self.intel_on();
        enabled.retain(|e| e != id);
        if on {
            enabled.push(id.to_owned());
        }
        let key = self
            .intel_config_key()
            .ok_or("the review's repository isn't known yet")?;
        let value = if enabled.is_empty() {
            Value::Null
        } else {
            json!(enabled)
        };
        ConfigFile::shared().set(&self.store, &key, &value)?;
        if !on {
            // Turned off by the reviewer: an agent doesn't start it again for this review.
            lock(&self.agent_intel).retain(|i| *i != id);
            for server in self.intel.now().iter().filter(|l| l.id() == id) {
                server.stop().await;
            }
        }
        Ok(())
    }

    /// The language server that answers for `path`: one that serves it and is on for this
    /// repository. `None` means nit's own reading answers. When more than one does, the first
    /// that can: one of yours that isn't there leaves the file to nit's own.
    pub async fn server_for(&self, path: &str) -> Option<Arc<nit_lsp::Lsp>> {
        let on = self.intel_live();
        let servers = self.intel.now().into_iter();
        first_usable(
            servers
                .filter(|l| l.serves(path) && on.iter().any(|id| id == l.id()))
                .collect(),
        )
        .await
    }

    pub fn valid_path(&self, path: &str) -> bool {
        !path.is_empty() && git::safe_path(&self.root, path).is_ok()
    }

    /// Drafts a request names (all without `ids`) that say something and are the reviewer's own.
    pub fn drafts_to_send(&self, ids: Option<&Value>) -> Vec<Draft> {
        let only: Option<BTreeSet<&str>> = ids
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect());
        self.store
            .drafts()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| {
                d.proposal.is_none() && (!d.body.trim().is_empty() || d.suggestion.is_some())
            })
            .filter(|d| only.as_ref().is_none_or(|ids| ids.contains(d.id.as_str())))
            .collect()
    }

    /// The comments, each on removed lines placed where those lines are in this review's base: one
    /// written against another base has another file's line numbers.
    pub async fn placed_drafts(&self) -> Result<Vec<Draft>, nit_app::store::StoreError> {
        let mut drafts = self.store.drafts()?;
        for d in drafts.iter_mut().filter(|d| on_removed_lines(d)) {
            if let Some(at) = removed_at(&self.root, &self.merge_base(), d).await {
                move_to(d, at);
            }
        }
        Ok(drafts)
    }

    /// `drafts` as their pull request has the lines: GitHub takes a removed line by its number in
    /// the pull request's own base. In a review compared with another base, a comment on lines
    /// that one doesn't have goes on the file, quoting them.
    pub async fn on_pull_request(&self, mut drafts: Vec<Draft>) -> Vec<Draft> {
        if !drafts.iter().any(on_removed_lines) {
            return drafts;
        }
        let github = self.github.state(false).await;
        let Some(own) = github["pr"]["mergeBase"].as_str() else {
            return drafts;
        };
        if *own == *self.merge_base() {
            return drafts;
        }
        for d in drafts.iter_mut().filter(|d| on_removed_lines(d)) {
            match removed_at(&self.root, own, d).await {
                Some(at) => move_to(d, at),
                None => onto_the_file(d),
            }
        }
        drafts
    }

    /// Ask threads follow their lines when the file changes, or become outdated.
    pub async fn place_asks(&self) -> Vec<AskThread> {
        let mut threads = self.store.asks().unwrap_or_default();
        let mut files: HashMap<String, Option<String>> = HashMap::new();
        for t in &mut threads {
            if t.outdated == Some(true) || t.side != Side::Additions || t.anchor.is_empty() {
                continue;
            }
            if !files.contains_key(&t.path) {
                files.insert(t.path.clone(), git::read_working(&self.root, &t.path).await);
            }
            let lines: Option<Vec<&str>> = files
                .get(&t.path)
                .and_then(Option::as_deref)
                .map(|f| f.split('\n').collect());
            let at = lines.and_then(|lines| locate_lines(&lines, &t.anchor, t.start));
            if at == Some(t.start) {
                continue;
            }
            match at {
                None => t.outdated = Some(true),
                Some(at) => {
                    t.end = at + t.end - t.start;
                    t.start = at;
                }
            }
            // A failed save only means the thread is placed again next time.
            let _ = self.store.save_ask(t);
        }
        threads
    }
}

pub type Shared = Arc<AppState>;

/// A comment of its own (not a reply) on lines the change removed.
fn on_removed_lines(d: &Draft) -> bool {
    let reply = d.reply_to.as_ref().is_some_and(|r| !r.is_empty());
    d.side == Side::Deletions && d.start != 0 && !reply
}

/// Where the lines a comment is about are in its file at `merge_base`.
async fn removed_at(root: &std::path::Path, merge_base: &str, d: &Draft) -> Option<u32> {
    let text = git::read_at_ref(root, merge_base, &d.path).await.ok()??;
    let lines: Vec<&str> = text.split('\n').collect();
    locate_lines(&lines, &d.anchor, d.start)
}

fn move_to(d: &mut Draft, at: u32) {
    d.end = at + d.end - d.start;
    d.start = at;
}

/// A comment whose lines its pull request doesn't have: on the file, with the lines quoted.
fn onto_the_file(d: &mut Draft) {
    (d.start, d.end) = (0, 0);
    if !d.anchor.is_empty() {
        let quoted: Vec<String> = d.anchor.iter().map(|l| format!("    {l}")).collect();
        d.body = format!("{}\n\n{}", quoted.join("\n"), d.body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(lines: &[&str], start: u32) -> Draft {
        serde_json::from_value(serde_json::json!({
            "id": "draft-1", "path": "a.txt", "side": "deletions", "start": start,
            "end": start + u32::try_from(lines.len()).unwrap() - 1,
            "body": "why?", "suggestion": null, "anchor": lines,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn a_comment_on_removed_lines_follows_them_to_another_base() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "t"],
        ] {
            git::run(root, args).await;
        }
        std::fs::write(root.join("a.txt"), "new\none\ntwo\n").unwrap();
        git::run(root, ["add", "."]).await;
        git::run(root, ["commit", "-qm", "a"]).await;

        // Line 1 where it was written, line 2 at this base.
        let mut d = removed(&["one", "two"], 1);
        assert!(on_removed_lines(&d));
        let at = removed_at(root, "HEAD", &d).await;
        assert_eq!(at, Some(2));
        move_to(&mut d, 2);
        assert_eq!((d.start, d.end), (2, 3));

        // Lines this base never had: on the file, and still saying which lines.
        let mut gone = removed(&["three"], 1);
        assert_eq!(removed_at(root, "HEAD", &gone).await, None);
        onto_the_file(&mut gone);
        assert_eq!((gone.start, gone.body.as_str()), (0, "    three\n\nwhy?"));
        assert!(!on_removed_lines(&gone));
    }

    #[test]
    fn a_patch_serves_until_the_tree_changes_and_not_for_ever() {
        let secs = Duration::from_secs;
        assert!(serves(secs(1), false), "two seconds without a watcher");
        assert!(!serves(secs(3), false));
        assert!(serves(secs(20), true), "nothing changed since");
        assert!(
            !serves(secs(31), true),
            "an ignored tracked file sends no event"
        );
    }
}
