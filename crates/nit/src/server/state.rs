//! What every request about one review reads: where it is, its store, its patch and its pages.

use nit_repo::review_patch::ReviewPatch;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::broadcast;

use super::api::{fail, internal, q, ApiError};
use super::servers::{Lineup, Servers};
use nit_ai::jobs::Agent;
use nit_app::conf::settings::{RepoAi, RepoScope};
use nit_app::conf::{self, file::ConfigFile};
use nit_app::store::{Store, StoreError};
use nit_app::sync::lock;
use nit_app::types::{AskThread, Draft, LiveEvent, Side};
use nit_code::navigate::Navigator;
use nit_code::patch::locate_lines;
use nit_repo::{git, github};

/// How long a patch serves where nothing watches the tree for changes.
const FRESH: Duration = Duration::from_secs(2);
/// How long a patch serves while the watcher has seen no change. Not for ever: a tracked file
/// that `.gitignore` names sends no event that counts.
const UNCHANGED: Duration = Duration::from_secs(30);

/// A patch, when it was read, and how many changes the tree had seen by then.
struct Kept {
    at: Instant,
    change: u64,
    files: Arc<nit_repo::review_patch::ReviewPatch>,
}

/// Whether a patch read `age` ago is still the patch. `changed` is whether the watcher has seen
/// the tree change since, `None` without a watcher.
fn serves(age: Duration, changed: Option<bool>) -> bool {
    match changed {
        Some(changed) => !changed && age < UNCHANGED,
        None => age < FRESH,
    }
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
    /// The language servers nit knows and those you declared, shared by a checkout's reviews. None
    /// answers until it is turned on for the repository ([`AppState::server_for`]).
    pub intel: Servers,
    /// The servers an agent's question started for this review, off for the repository
    /// (`intel::for_agent`): they answer like one turned on, until the review closes.
    pub agent_intel: Mutex<BTreeSet<String>>,
    /// Why each server on by default doesn't start here on its own, as last looked at
    /// ([`AppState::held_back`]): a server's program doesn't move between questions.
    held: Mutex<HashMap<String, (Instant, Option<String>)>>,
    pub github: github::GitHub,
    pub agent: Agent,
    /// What every open page hears, as JSON lines.
    pub live: broadcast::Sender<String>,
    /// The same, numbered and the latest kept: a page that reconnects resumes from it.
    pub events: Arc<super::event_log::EventLog>,
    /// The port nit serves on.
    pub port: u16,
    /// The repository as config.toml names it in `[repo."…"]`: its origin, or its path.
    pub repo: String,
    /// The origin remote's key (`host/owner/name`, lowercase), when the repository has one.
    pub origin: Option<String>,
    /// The repository's main worktree folder; `root` may be a linked worktree.
    pub main_root: PathBuf,
    /// Your plugins, shared by every review.
    pub plugins: Arc<nit_plugins::Plugins>,
    /// What this review tells the nit that holds it.
    pub nit: Arc<crate::notes::Nit>,
    /// The security scanners' scan of the review (`security.rs`).
    pub security: super::security::Scans,
    /// Set when nit stops serving (a restart): every live connection closes, so pages reconnect
    /// to whichever nit serves next.
    pub stopping: tokio::sync::watch::Sender<bool>,
    /// When a request last asked about this review, and how many pages are connected: what
    /// decides it is idle (`daemon::idle`).
    pub last_used: Mutex<Instant>,
    pub sockets: AtomicUsize,
    /// Opened as a pull request in its own worktree: a moved head on GitHub is a change to the
    /// code under review. For a local branch it isn't, until it is pulled.
    pub pr_review: bool,
    /// The base is the origin's default branch, taken because the host wasn't asked which
    /// branch the pull request is against: the page says so.
    pub base_assumed: bool,
    /// Definitions outside the checkout the language servers gave lately, by id: the only files
    /// outside it the page can have read (`/api/outside`), and only by id, never by path.
    pub outside: Mutex<Vec<(u64, nit_lsp::code_intel::Place)>>,
    /// Your coding agent's place in this review (`desk.rs`).
    pub desk: Mutex<super::desk::Desk>,
    /// What the watcher keeps of the pull request, the tree and the page (`watch.rs`).
    pub watched: super::watch::Watched,
    /// The patch as last read, with and without whitespace changes: `[plain, ignore_space]`.
    patches: [KeptPatch; 2],
    /// What each commit listed changed, by its id.
    pub commit_sizes: tokio::sync::Mutex<HashMap<String, git::CommitSize>>,
    /// The review's sorted files, for the next load of the same patch.
    pub sorted: super::review::SortedReviews,
    sent_settings: Mutex<String>,
    /// Your viewed marks kept the same here and on the pull request.
    pub marks: super::marks::Sync,
    /// Held while the review's rating is worked out (`rating.rs`): one at a time.
    pub rating: tokio::sync::Mutex<()>,
    /// Told once a page has the review's file list: work that can wait for the first screen
    /// waits for this.
    pub shown: tokio::sync::Notify,
    /// Who knows the code the review changes, as read so far (`people.rs`).
    pub people: super::people::People,
    /// The extensions of the checkout's own code, and when they were read (`intel.rs`).
    pub own_extensions: Mutex<Option<(Instant, Arc<std::collections::BTreeSet<String>>)>>,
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

/// What a review is, as the daemon opened it: none of it changes while it is open.
pub struct Opened {
    pub id: String,
    pub root: PathBuf,
    pub base: String,
    pub branch: String,
    /// `project:branch`.
    pub review: String,
    pub repo: String,
    /// The origin remote's key (`host/owner/name`, lowercase), when the repository has one.
    pub origin: Option<String>,
    /// The repository's main worktree folder; `root` may be a linked worktree.
    pub main_root: PathBuf,
    pub port: u16,
    pub plugins: Arc<nit_plugins::Plugins>,
    pub nit: Arc<crate::notes::Nit>,
    pub pr_review: bool,
    pub base_assumed: bool,
    /// HEAD as the review opened.
    pub head: String,
}

/// What a review is read with, made for it as it opens.
pub struct Parts {
    pub intel: Servers,
    pub store: Arc<Store>,
    pub nav: Navigator,
    pub github: github::GitHub,
    pub agent: Agent,
    pub live: broadcast::Sender<String>,
}

impl AppState {
    #[must_use]
    pub fn new(opened: Opened, parts: Parts) -> Self {
        let Opened {
            id,
            root,
            base,
            branch,
            review,
            repo,
            origin,
            main_root,
            port,
            plugins,
            nit,
            pr_review,
            base_assumed,
            head,
        } = opened;
        let Parts {
            intel,
            store,
            nav,
            github,
            agent,
            live,
        } = parts;
        let events = super::event_log::EventLog::follow(&live);
        let state = Self {
            id,
            events,
            intel,
            agent_intel: Mutex::new(BTreeSet::new()),
            held: Mutex::new(HashMap::new()),
            root,
            base,
            branch,
            review,
            store,
            nav,
            github,
            agent,
            live,
            port,
            repo,
            origin,
            main_root,
            plugins,
            nit,
            security: super::security::Scans::default(),
            stopping: tokio::sync::watch::Sender::new(false),
            last_used: Mutex::new(Instant::now()),
            sockets: AtomicUsize::new(0),
            pr_review,
            base_assumed,
            outside: Mutex::new(Vec::new()),
            desk: Mutex::default(),
            watched: super::watch::Watched::new(head),
            patches: [tokio::sync::Mutex::new(None), tokio::sync::Mutex::new(None)],
            commit_sizes: tokio::sync::Mutex::default(),
            sorted: super::review::SortedReviews::default(),
            sent_settings: Mutex::new(String::new()),
            marks: super::marks::Sync::default(),
            rating: tokio::sync::Mutex::new(()),
            shown: tokio::sync::Notify::new(),
            people: super::people::People::default(),
            own_extensions: Mutex::new(None),
        };
        *lock(&state.sent_settings) =
            serde_json::to_string(&state.settings_now()).unwrap_or_default();
        state
    }

    /// The review's patch; `ignore_space` is the one read with whitespace changes hidden. The page
    /// and navigation read it often, so one read serves until the watcher sees the tree change
    /// (for two seconds where there is no watcher). Requests that arrive while it is being read
    /// wait for that read instead of starting git again.
    pub async fn patch(&self, ignore_space: bool) -> Arc<String> {
        let patch = self.files(ignore_space).await.whole().await;
        // What the navigator is asked about: it reads this one rather than copying it.
        if !ignore_space {
            self.nav.offer(&patch);
        }
        patch
    }

    /// The review's files, each one's part of [`Self::patch`] written when asked for: kept as the
    /// patch is. The page reads a few files of a big change, and the whole patch isn't written
    /// until something reads all of it.
    pub async fn files(&self, ignore_space: bool) -> Arc<ReviewPatch> {
        self.read_files(ignore_space, false).await
    }

    /// The paths the review changes, each once, from its file list: none of the patch is written
    /// for them.
    pub async fn changed_paths(&self) -> Vec<String> {
        let files = self.files(false).await;
        let mut seen = std::collections::HashSet::new();
        files
            .files()
            .iter()
            .flat_map(|f| nit_code::patch::changed_paths(f.head()))
            .filter(|p| seen.insert(p.clone()))
            .collect()
    }

    /// The review's files read now, whatever is kept ([`Self::patch_now`]).
    pub async fn files_now(&self) -> Arc<ReviewPatch> {
        self.read_files(false, true).await
    }

    async fn read_files(&self, ignore_space: bool, now: bool) -> Arc<ReviewPatch> {
        self.watched.tree.settled().await;
        let mut kept = self.patches[usize::from(ignore_space)].lock().await;
        // Counted before git runs: a change during the read makes the next request read again.
        let change = self.watched.tree.changes.load(Ordering::SeqCst);
        if let Some(k) = kept.as_ref().filter(|_| !now) {
            let watched = self.watched.tree.watched.load(Ordering::SeqCst);
            if serves(k.at.elapsed(), watched.then_some(k.change != change)) {
                return Arc::clone(&k.files);
            }
        }
        let files =
            nit_repo::assemble::review_patch(&self.root, &self.merge_base(), ignore_space).await;
        *kept = Some(Kept {
            at: Instant::now(),
            change,
            files: Arc::clone(&files),
        });
        files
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
        let change = self.watched.tree.changes.load(Ordering::SeqCst);
        let (branch, now) = tokio::join!(
            git::current_branch(&self.root),
            super::watch::where_it_stands(&self.root, &self.base),
        );
        let (head, merge_base) = now.filter(|_| branch == self.branch)?;
        if *merge_base != *self.merge_base() {
            self.nav.move_merge_base(&merge_base);
            // Waits for a read under way, which was against the old one.
            for kept in &self.patches {
                *kept.lock().await = None;
            }
        }
        *lock(&self.watched.opened_head) = head;
        Some(change)
    }

    /// How many changes to the tree the watcher has seen.
    #[must_use]
    pub fn changes_seen(&self) -> u64 {
        self.watched.tree.changes.load(Ordering::SeqCst)
    }

    /// The page has the patch with this fingerprint ([`ReviewPatch::rev`]) now, read when the
    /// tree had seen `included` changes: later ones are looked for, whether or not the watcher
    /// already looked while this load was on its way.
    pub fn loaded(&self, fingerprint: String, included: Option<u64>) {
        lock(&self.watched.page).loaded(fingerprint);
        if included != Some(self.changes_seen()) {
            self.watched.unlooked.store(true, Ordering::SeqCst);
            self.watched.nudge.notify_one();
        }
        // A permit: the warm-up may start waiting after this.
        self.shown.notify_one();
    }

    /// Runs a write of nit's own to the working tree (a resolve, an applied suggestion, an undo):
    /// its file events raise no marker, and the patch it leaves counts as the page's when the
    /// page had the one before it. Only a change nit didn't make marks the review out of date.
    pub async fn own_write<T>(&self, write: impl std::future::Future<Output = T>) -> T {
        // The kept patch, unless a change since was heard: the one the page may have.
        let before = self.files(false).await.rev().to_owned();
        *lock(&self.watched.own_write) = Some(Instant::now());
        let out = write.await;
        // Again from its end: the watcher must not look before what it left is recorded.
        *lock(&self.watched.own_write) = Some(Instant::now());
        // Read whole: the OS may not have reported what nit just wrote yet.
        nit_repo::watched::forget(&self.root);
        let after = self.files_now().await.rev().to_owned();
        lock(&self.watched.page).nit_wrote(&before, &after);
        out
    }

    pub fn publish(&self, event: &LiveEvent) {
        if let Ok(line) = serde_json::to_string(event) {
            // No page open is fine: nobody to tell.
            let _ = self.live.send(line);
        }
    }

    fn settings_now(&self) -> LiveEvent {
        let config = &ConfigFile::shared().get().config;
        LiveEvent::Settings {
            prefs: Box::new(conf::page::prefs(config)),
            theme: conf::page::theme(self.store.setting("theme"), config),
        }
    }

    /// Tells every page when the shared settings changed, here or in another nit.
    pub fn push_settings(&self) {
        let now = self.settings_now();
        let Ok(key) = serde_json::to_string(&now) else {
            return;
        };
        let mut sent = lock(&self.sent_settings);
        if *sent == key {
            return;
        }
        *sent = key;
        drop(sent);
        self.publish(&now);
    }

    /// Which repository this review belongs to, for per-repository config such as the reviewer.
    #[must_use]
    pub fn repo_scope(&self) -> RepoScope {
        RepoScope {
            origin: self.origin.clone(),
            main: self.main_root.clone(),
            pick: self.ai_pick(),
        }
    }

    fn ai_pick_key(&self) -> String {
        format!("ai-pick:{}", self.review)
    }

    /// What you picked to run AI in this review alone, over the saved choices.
    #[must_use]
    pub fn ai_pick(&self) -> Option<RepoAi> {
        serde_json::from_value(self.store.setting(&self.ai_pick_key())).ok()
    }

    /// Keeps the pick with the review; one that sets nothing goes back to the saved choices.
    ///
    /// # Errors
    /// The store can't be written.
    pub fn pick_ai(&self, ai: &RepoAi) -> Result<(), StoreError> {
        let kept = if ai.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::json!(ai)
        };
        self.store.set_setting(&self.ai_pick_key(), &kept)
    }

    /// The repository's id: what the language servers turned on for it are kept under.
    fn project(&self) -> &str {
        self.review.split_once(':').map_or(&self.review, |(p, _)| p)
    }

    fn intel_key(&self) -> String {
        format!("intel:{}", self.project())
    }

    /// The language servers on for this repository: those it turned on in config.toml's
    /// `[repo."…"]`, and those on by default (`[languages.<id>] on`) that it didn't turn off and
    /// that run nothing of the branch's here ([`AppState::held_back`]). With neither, tree-sitter
    /// answers.
    pub async fn intel_on(&self) -> Vec<String> {
        let config = ConfigFile::shared().get();
        let config = &config.config;
        let mut on = config
            .repo
            .get(&self.repo)
            .map_or_else(Vec::new, |r| r.language_servers.clone());
        for id in config.default_servers() {
            let chosen = config.repo_server(&self.repo, &id);
            if chosen.is_none() && !on.contains(&id) && self.held_back(&id).await.is_none() {
                on.push(id);
            }
        }
        on
    }

    /// Why server `id`, on by default, doesn't start here unless the repository turns it on:
    /// [`nit_lsp::Lsp::held_back`], looked at again after half a minute. A server nit doesn't
    /// have is held back too.
    pub async fn held_back(&self, id: &str) -> Option<String> {
        const FOR: Duration = Duration::from_secs(30);
        if let Some((at, why)) = lock(&self.held).get(id) {
            if at.elapsed() < FOR {
                return why.clone();
            }
        }
        let server = self.intel.now().into_iter().find(|l| l.id() == id);
        let why = match server {
            Some(server) => server.held_back().await,
            None => Some(format!("nit has no language server \"{id}\".")),
        };
        lock(&self.held).insert(id.to_owned(), (Instant::now(), why.clone()));
        why
    }

    /// The servers that answer for this review: those on for the repository, and those an
    /// agent's question started.
    pub async fn intel_live(&self) -> Vec<String> {
        let mut on = self.intel_on().await;
        on.extend(lock(&self.agent_intel).iter().cloned());
        on
    }

    /// Moves this repository's language servers from nit's database into config.toml, once.
    pub fn migrate_intel(&self) {
        conf::migrate::repo(
            ConfigFile::shared(),
            &self.store,
            &self.intel_key(),
            &self.repo,
        );
    }

    /// Turns the language server `id` on or off for this repository, or back to its language's
    /// default for `None`. One that ends up off stops.
    ///
    /// # Errors
    /// When config.toml can't be written.
    pub async fn set_intel(&self, id: &str, on: Option<bool>) -> Result<(), String> {
        let file = ConfigFile::shared();
        let changes = conf::languages::for_repo(&file.get().config, &self.repo, id, on);
        let pairs: Vec<(&str, Value)> = changes
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        conf::page::set_all(file, &self.store, &pairs)?;
        if !self.intel_on().await.iter().any(|e| e == id) {
            // Turned off by the reviewer: an agent doesn't start it again for this review.
            lock(&self.agent_intel).retain(|i| *i != id);
            for server in self.intel.now().iter().filter(|l| l.id() == id) {
                server.stop().await;
            }
        }
        Ok(())
    }

    /// The language server that answers for `path`: the one chosen for its language
    /// (`[languages.<id>] server`, else nit's choice), when it is on for this repository and
    /// there. `None` means nit's own reading answers. A file of no language of nit's has any of
    /// yours that is on, serves it and isn't a linter: the first that can.
    pub async fn server_for(&self, path: &str) -> Option<Arc<nit_lsp::Lsp>> {
        let on = self.intel_live().await;
        let is_on = |l: &nit_lsp::Lsp| on.iter().any(|id| id == l.id());
        let lineup = Lineup::of(&ConfigFile::shared().get().config);
        let answers = lineup.answers(path);
        let servers = self.intel.now().into_iter();
        first_usable(
            servers
                .filter(|l| l.serves(path) && is_on(l))
                .filter(|l| match &answers {
                    Some(id) => l.id() == id,
                    None => !lineup.is_linter(l.id()),
                })
                .collect(),
        )
        .await
    }

    /// Your servers that check `path` beside the one that answers (`[languages.<id>] linters`),
    /// those on for this repository and there. They answer nothing but problems.
    pub async fn linters_for(&self, path: &str) -> Vec<Arc<nit_lsp::Lsp>> {
        let on = self.intel_live().await;
        let linters = Lineup::of(&ConfigFile::shared().get().config).linters(path);
        let mut out = Vec::new();
        for l in self.intel.now() {
            let listed = linters.iter().any(|id| id == l.id());
            if listed && l.serves(path) && on.iter().any(|id| id == l.id()) && l.usable().await {
                out.push(l);
            }
        }
        out
    }

    pub fn valid_path(&self, path: &str) -> bool {
        !path.is_empty() && git::safe_path(&self.root, path).is_ok()
    }

    /// A file's two sides the query names (`path`, and `prev` at the base, `path` when not
    /// given), when both are files inside the checkout.
    ///
    /// # Errors
    /// 400 when either isn't.
    pub fn sides_in<'q>(
        &self,
        query: &'q HashMap<String, String>,
    ) -> Result<(&'q str, &'q str), ApiError> {
        let path = q(query, "path");
        let prev = Some(q(query, "prev"))
            .filter(|p| !p.is_empty())
            .unwrap_or(path);
        if self.valid_path(path) && self.valid_path(prev) {
            Ok((path, prev))
        } else {
            Err(fail(400, "invalid path"))
        }
    }

    /// The draft `id`.
    ///
    /// # Errors
    /// 404 when there is none, 500 when the store can't be read.
    pub fn draft_or_404(&self, id: &str) -> Result<Draft, ApiError> {
        self.store
            .draft(id)
            .map_err(internal)?
            .ok_or_else(|| fail(404, "draft not found"))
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
    pub async fn placed_drafts(&self) -> Result<Vec<Draft>, StoreError> {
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
        let github = self.github.current(false).await;
        let Some(own) = github.ready().and_then(|r| r.pr.merge_base.as_deref()) else {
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

/// A review of the repository at `root`, against its own HEAD, as the daemon opens one: its
/// store and plugins in `data`, AI never locked.
#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "only tests call it")]
pub async fn for_tests(root: &std::path::Path, data: &std::path::Path) -> Shared {
    let head = git::out(root, ["rev-parse", "HEAD"]).await;
    let branch = git::current_branch(root).await;
    let store = Arc::new(Store::at(&data.join("nit.db"), "p:b").unwrap());
    let (live, _) = broadcast::channel(16);
    let license = nit_app::license::License::unlocked_for_tests(Arc::clone(&store));
    let origin = git::origin(root).await.map(|r| r.key());
    let main_root = git::main_root(root)
        .await
        .unwrap_or_else(|| root.to_owned());
    let opened = Opened {
        id: "test".into(),
        root: root.to_owned(),
        base: "HEAD".into(),
        branch: branch.clone(),
        review: "p:b".into(),
        repo: root.display().to_string(),
        origin,
        main_root,
        port: 0,
        plugins: nit_plugins::Plugins::new(
            data.join("plugins"),
            nit_plugins::Limits::default(),
            |_| {},
            |_| {},
        ),
        nit: Arc::new(crate::notes::Nit {
            notify: Box::new(|_| false),
        }),
        pr_review: false,
        base_assumed: false,
        head: head.clone(),
    };
    let parts = Parts {
        intel: Servers::new(&Arc::default(), root),
        agent: Agent::new(
            root,
            "p",
            Arc::clone(&store),
            live.clone(),
            Arc::new(license),
        ),
        store,
        nav: Navigator::open(root, &head).await.unwrap(),
        github: github::GitHub::new(root, &branch, None),
        live,
    };
    Arc::new(AppState::new(opened, parts))
}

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
        assert!(serves(secs(1), None), "two seconds without a watcher");
        assert!(!serves(secs(3), None));
        assert!(serves(secs(20), Some(false)), "nothing changed since");
        assert!(!serves(secs(0), Some(true)), "a change was seen");
        assert!(
            !serves(secs(31), Some(false)),
            "an ignored tracked file sends no event"
        );
    }
}
