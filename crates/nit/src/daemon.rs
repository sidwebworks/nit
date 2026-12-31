//! One nit for every review. The daemon serves each open review under `/r/<id>/` and the
//! Launchpad at `/`, and listens on a local socket beside a held lock file for the CLI
//! (`link.rs`), one JSON line asked and one answered per connection.
//!
//! Signing in: only the CLI can mint a link (a one-time token, good for two minutes), and
//! following it gives the browser a cookie holding this install's secret. Nothing secret is ever
//! in a URL; every request but the page's own files, the sign-in link and an agent's `/mcp/`
//! needs the cookie.
//!
//! Idle: a review nobody has asked about for 15 minutes, with no page connected and no AI pass or
//! job running, is closed (its language server stops with it) and reopens on its next request.
//! The daemon stays until it is stopped (`stays`). Set not to keep running, it exits once no review
//! is open and nothing has asked for 10 minutes, unless it runs as a login service.
//! `NIT_IDLE_SECS` sets both, for tests.

pub(crate) mod events;
pub(crate) mod launchpad;
pub(crate) mod license;
mod links;
#[cfg(target_os = "macos")]
mod menubar;
pub mod notify;
pub(crate) mod operations;
mod routes;
mod services_menu;
mod settings;
mod socket;
mod spec;
pub(crate) mod update;

pub use spec::{specs, Spec};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::header;
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, watch};

use crate::server::{self, AppState, Shared};
use crate::this_nit::{
    address, build, files, in_query, owner, preferred_port, private_dir, review_path, VERSION,
};
use nit_ai::jobs;
use nit_app::error::{explained, NitError};
use nit_app::store::{data_dir, Store};
use nit_app::sync::{lock, Turns};
use nit_app::term;
use nit_app::types::now_ms;
use nit_code::navigate::Navigator;
use nit_repo::{git, github};

const REVIEW_IDLE: Duration = Duration::from_mins(15);
const DAEMON_IDLE: Duration = Duration::from_mins(10);
/// How long a daemon that is stopping waits for its connections to end.
const STOP_WITHIN: Duration = Duration::from_secs(5);
const LINK_TTL: Duration = Duration::from_secs(120);
/// How many recent reviews are remembered for reopening and for the Launchpad.
const REMEMBERED: usize = 50;

fn idle_after(default: Duration) -> Duration {
    nit_app::env::idle_after().unwrap_or(default)
}

/// Whether a review may be closed: nothing asked about it for `after`, no page connected, no AI
/// work running.
#[must_use]
pub fn idle(last_used: Instant, pages: usize, busy: bool, now: Instant, after: Duration) -> bool {
    pages == 0 && !busy && now.saturating_duration_since(last_used) >= after
}

/// Whether the daemon may exit: no review open and nothing asked for `after`, and not one that
/// stays up until it is stopped.
#[must_use]
pub fn done(
    open: usize,
    last_request: Instant,
    now: Instant,
    after: Duration,
    stays: bool,
) -> bool {
    !stays && open == 0 && now.saturating_duration_since(last_request) >= after
}

/// Whether a daemon stays up with no review open: a login service, or one told to keep running.
/// Not one whose nit was removed.
#[must_use]
pub fn stays(service: bool, keep_running: bool, installed: bool) -> bool {
    installed && (service || keep_running)
}

/// A review the daemon holds: its state, and its routes built over it.
#[derive(Clone)]
pub struct Open {
    pub state: Shared,
    pub spec: Spec,
    router: Router,
}

pub struct Daemon {
    pub port: u16,
    pub build: String,
    /// A login service: it was started as one, or was made one from Settings since.
    service: AtomicBool,
    /// The program this daemon runs, to see whether it is still installed.
    exe: Option<PathBuf>,
    secret: String,
    links: Mutex<HashMap<String, Instant>>,
    reviews: Mutex<HashMap<String, Open>>,
    /// A review opens once however many ask for it at the same time; other reviews don't wait.
    opening: Turns<String>,
    /// The language server per checkout, shared by its reviews while any is open.
    intel: Arc<server::servers::Pool>,
    last_request: Mutex<Instant>,
    pub stopping: watch::Sender<bool>,
    /// The shared settings, for the Launchpad's page.
    settings: Store,
    /// Community or Pro: the AI jobs layer of every review asks it.
    pub license: Arc<nit_app::license::License>,
    waiting: tokio::sync::Mutex<Option<(Instant, launchpad::Waiting)>>,
    /// Every notification nit shows on your device goes through it (`notify.rs`).
    pub notifier: Arc<notify::Notifier>,
    /// Your plugins (`~/.config/nit/plugins`), shared by every review.
    pub plugins: Arc<nit_plugins::Plugins>,
    /// nit's own update (`update.rs`).
    updater: update::Updater,
    /// Work that outlives the page that started it (`operations.rs`).
    operations: operations::Operations,
}

/// Your plugins. A command's `ctx:open_url` opens the browser as `nit` does, on this runtime: a
/// plugin's own thread has no process driver.
fn plugins() -> Arc<nit_plugins::Plugins> {
    let runtime = tokio::runtime::Handle::try_current().ok();
    let plugins = nit_plugins::Plugins::new(
        nit_plugins::Plugins::dir_for_user(),
        nit_plugins::Limits::default(),
        move |url| {
            if let Some(runtime) = &runtime {
                runtime.spawn(async move { crate::opener::open_url(&url).await });
            }
        },
        |line| term::log(&term::color::dim(line), &[]),
    );
    plugins.follow(|name| {
        nit_app::conf::file::ConfigFile::shared()
            .get()
            .config
            .plugin_on(name)
    });
    plugins.follow_options(|name| {
        let config = nit_app::conf::file::ConfigFile::shared()
            .get()
            .config
            .clone();
        let mut options = config
            .plugins
            .get(name)
            .map_or_else(serde_json::Map::new, |plugin| plugin.options.clone());
        if let Some(core) = config.security.core_options(name) {
            options.extend(core);
        }
        if name == "github" {
            if let Some(token) = nit_repo::github::api::token_now("github.com") {
                options.insert("token".into(), json!(token));
            }
            if let Some(at) = nit_repo::github::api::test_server() {
                options.insert("rest".into(), json!(at));
                options.insert("api".into(), json!(format!("{at}/graphql")));
            }
        }
        options
    });
    plugins
}

/// This install's secret: made once, kept where only you can read it.
fn secret() -> anyhow::Result<String> {
    let file = data_dir().join("secret");
    if let Ok(s) = std::fs::read_to_string(&file) {
        if s.trim().len() >= 32 {
            return Ok(s.trim().to_owned());
        }
    }
    let made = nit_app::id::new_secret();
    write_private(&file, &made)?;
    Ok(made)
}

/// Writes a file only you can read, from the moment it exists: made readable by all and
/// closed off afterwards, it could be read in between.
fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut made = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    // One that was already there keeps the mode it had: closed off before anything is in it.
    made.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    made.write_all(text.as_bytes())
}

/// How long the warm-up on opening waits for a page's first screen before it starts anyway.
const WARM_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
/// Reviews warming up at once, at most: warm-up reads the whole patch, parses, rates and reads
/// the checkout. A couple at once bounds the memory and CPU spike when many reviews open.
static WARM_UPS: LazyLock<tokio::sync::Semaphore> =
    LazyLock::new(|| tokio::sync::Semaphore::new(2));
/// Fully opened reviews kept at once, at most: opening another closes the one asked about
/// longest ago that no page is connected to and no agent is using.
const MAX_OPEN_REVIEWS: usize = 4;

impl Daemon {
    /// # Errors
    /// When the data folder or the database can't be opened.
    pub fn new(port: u16, service: bool) -> anyhow::Result<Self> {
        let settings = Store::open("")?;
        // What the nit before this one was doing when it stopped: nobody knows how far it got.
        settings.interrupt_keys(&server::idempotency::outcome_unknown())?;
        operations::Operations::interrupt(&settings);
        Ok(Self {
            port,
            build: build(),
            service: AtomicBool::new(service),
            exe: std::env::current_exe().ok(),
            secret: secret()?,
            links: Mutex::new(HashMap::new()),
            reviews: Mutex::new(HashMap::new()),
            opening: Turns::default(),
            intel: Arc::default(),
            last_request: Mutex::new(Instant::now()),
            stopping: watch::Sender::new(false),
            settings,
            license: Arc::new(nit_app::license::License::new(Arc::new(Store::open("")?))),
            waiting: tokio::sync::Mutex::new(None),
            notifier: Arc::new(notify::Notifier::new(
                Store::open("")?,
                // An open tab shows what the system can't: every page hears it on its live
                // connection, as it hears the update offer.
                Box::new(|n: &crate::notes::Note| {
                    nit_app::upgrade::publish(
                        &nit_app::types::LiveEvent::Notify {
                            title: n.title.clone(),
                            body: n.body.clone(),
                            to: n.to.clone(),
                        },
                        false,
                    );
                }),
            )),
            plugins: plugins(),
            updater: update::Updater::default(),
            operations: operations::Operations::default(),
        })
    }

    pub fn service(&self) -> bool {
        self.service.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn set_service(&self, on: bool) {
        self.service.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Shows a notification on your device, as your settings, what was said before and the
    /// window in front allow (`notify::Notifier::send`).
    pub fn notify(&self, note: &crate::notes::Note) -> bool {
        self.notifier.send_as_set(note)
    }

    /// The handle a review tells this nit through.
    fn nit(&self) -> Arc<crate::notes::Nit> {
        let notifier = Arc::clone(&self.notifier);
        Arc::new(crate::notes::Nit {
            notify: Box::new(move |note| notifier.send_as_set(note)),
        })
    }

    /// A link that signs a browser in once, then lands on `to`.
    pub fn link(&self, to: &str) -> String {
        let token = nit_app::id::new_token();
        let mut links = lock(&self.links);
        links.retain(|_, at| at.elapsed() < LINK_TTL);
        links.insert(token.clone(), Instant::now());
        format!("{}/auth/{token}?to={}", address(self.port), in_query(to))
    }

    fn signed_in(&self, headers: &axum::http::HeaderMap) -> bool {
        let digest = |s: &str| Sha256::digest(s.as_bytes());
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|h| h.to_str().ok())
            .flat_map(|h| h.split(';'))
            .filter_map(|c| c.trim().strip_prefix("nit="))
            .any(|c| digest(c) == digest(&self.secret))
    }

    /// The reviews open now.
    #[must_use]
    pub fn open_reviews(&self) -> Vec<Open> {
        lock(&self.reviews).values().cloned().collect()
    }

    /// Opens the review `spec` names, or finds it open.
    ///
    /// # Errors
    /// Explained, when its branch and base share no history or its data can't be opened.
    pub async fn open(&self, spec: Spec) -> anyhow::Result<Open> {
        let _one = self.opening.take(spec.id.clone()).await;
        let found = lock(&self.reviews).get(&spec.id).cloned();
        match found {
            // Its folder moved to another branch since: what it knew (its pull request, its
            // drafts' branch) is another review's, and it opens again as the folder is now.
            Some(open) if git::current_branch(&open.state.root).await != open.state.branch => {
                lock(&self.reviews).remove(&spec.id);
                let _ = open.state.stopping.send(true);
                open.state.agent.stop();
                self.load(spec).await
            }
            Some(open) => Ok(open),
            None => self.load(spec).await,
        }
    }

    /// The review `id`, opened again when it was closed. `None` when no review has that id.
    pub async fn review(&self, id: &str) -> Option<anyhow::Result<Open>> {
        if let Some(open) = lock(&self.reviews).get(id).cloned() {
            return Some(Ok(open));
        }
        let spec = spec::find(id)?;
        Some(self.open(spec).await)
    }

    /// The review `id`, opened again when it was closed: a 404 when no review has that id, a 410
    /// saying why when it can't be opened.
    ///
    /// # Errors
    /// As said.
    pub async fn review_or(&self, id: &str) -> Result<Open, server::ApiError> {
        match self.review(id).await {
            Some(Ok(open)) => Ok(open),
            Some(Err(e)) => Err(unavailable(&e)),
            None => Err(no_such_review()),
        }
    }

    /// Reads a remembered review's change again, as its folder has it now: how much there is to
    /// read and its rating, for the Launchpad. It isn't opened, and one that is open is left as
    /// its page has it. False when there is nothing to read: its folder is gone, or has another
    /// branch checked out, whose review is another one.
    ///
    /// # Errors
    /// Explained, as for [`Self::open`].
    pub(super) async fn read_again(&self, spec: Spec) -> anyhow::Result<bool> {
        if !spec.root.is_dir() {
            return Ok(false);
        }
        let was = spec.branch.clone();
        let (state, _) = self.read(spec).await?;
        // Watched from now, without waiting: opening it later finds its checkout read, and reads
        // only what changed.
        let root = state.root.clone();
        tokio::spawn(async move { nit_repo::watched::read_ahead(&root).await });
        if !was.is_empty() && state.branch != was {
            return Ok(false);
        }
        server::read_again(&state).await;
        Ok(true)
    }

    async fn load(&self, spec: Spec) -> anyhow::Result<Open> {
        let (state, mut spec) = self.read(spec).await?;
        let root = spec.root.clone();
        state.github.warm();
        server::watch::watch_local(&state);
        server::watch_settings(Arc::downgrade(&state));
        state.migrate_intel();
        // The page asks what the change can break as soon as it shows a file, and an agent
        // asks first of all: worked out early, the answer is there (or under way) when they do.
        // Not before the first screen: reading the whole patch then slows the page it is for.
        // An agent opens no page: after a few seconds the warm-up starts anyway. At most
        // [`WARM_UPS`] reviews warm up at once, so opening several at once doesn't parse the
        // same machine's repos all at the same moment.
        let warm = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(WARM_AFTER, warm.shown.notified()).await;
            let Ok(_turn) = WARM_UPS.acquire().await else {
                return;
            };
            let patch = warm.patch(false).await;
            // With its rating, kept for the Launchpad: a kept one asks for neither. The
            // checkout's watch reads it once now, so a save is read again by its path.
            // The reviewers to suggest, too: one read of the history, and the People pane opens
            // on them.
            tokio::join!(
                warm.nav.impact(&patch),
                server::rated(&warm),
                nit_repo::watched::read_ahead(&warm.root),
                server::people::suggestions(&warm),
            );
        });
        spec.key.clone_from(&state.review);
        spec.branch.clone_from(&state.branch);
        spec.opened_at = now_ms();
        spec.archived_at = None; // opened again: back on the Launchpad
        spec::remember(&spec);
        let (branch, base) = spec.shown();
        term::log(
            &format!(
                "{} Opened {} {}",
                term::color::green("●"),
                folder(&root),
                term::color::dim(&format!("{branch} → {base} · {}", review_path(&spec.id)))
            ),
            &[],
        );
        let open = Open {
            router: server::router(Arc::clone(&state)),
            state,
            spec,
        };
        let closed = self.trim_open();
        lock(&self.reviews).insert(open.spec.id.clone(), open.clone());
        Self::notify_ai_of(&open);
        Self::cancel_plugins_on_close(&open);
        for o in &closed {
            let (branch, _) = o.spec.shown();
            term::log(
                &term::color::dim(&format!(
                    "○ Closed {} {branch}: keeping room for the review you opened",
                    folder(&o.spec.root)
                )),
                &[],
            );
        }
        if !closed.is_empty() {
            for o in &closed {
                let _ = o.state.stopping.send(true);
            }
            drop(closed);
            crate::memory::release_pages();
        }
        Ok(open)
    }

    /// Takes the least recently asked review that no page is connected to and no agent is busy
    /// with, while opening another would go past [`MAX_OPEN_REVIEWS`].
    fn trim_open(&self) -> Vec<Open> {
        let mut reviews = lock(&self.reviews);
        let mut closed = Vec::new();
        while reviews.len() >= MAX_OPEN_REVIEWS {
            let victim = reviews
                .iter()
                .filter(|(_, o)| {
                    o.state.sockets.load(std::sync::atomic::Ordering::SeqCst) == 0
                        && !o.state.agent.busy()
                })
                .min_by_key(|(_, o)| *lock(&o.state.last_used))
                .map(|(id, _)| id.clone());
            let Some(id) = victim else {
                break;
            };
            if let Some(o) = reviews.remove(&id) {
                closed.push(o);
            }
        }
        closed
    }

    /// What a review is read with, from its folder as it is now. Nothing watches it yet, and no
    /// request reaches it.
    async fn read(&self, spec: Spec) -> anyhow::Result<(Arc<AppState>, Spec)> {
        let root = spec.root.clone();
        if !root.is_dir() {
            return Err(explained(
                "This review's folder is gone",
                Some(format!("{} isn't there anymore.", term::tilde(&root))),
                "Open the review again with nit, from the repository.",
            ));
        }
        let branch = git::current_branch(&root).await;
        let spec = spec.on_branch(&branch);
        let Some(merge_base) = git::merge_base(&root, &spec.base).await else {
            return Err(explained(
                format!("{branch} and {} share no history", spec.base),
                Some("There's no commit both came from, so there's nothing to diff against.".into()),
                "If this is a shallow clone, run `git fetch --unshallow`. Or compare against another branch: nit <branch>",
            ));
        };
        let project = git::project_id(&root).await;
        let key = format!("{project}:{branch}");
        let store = Arc::new(Store::open(&key)?);
        let (live, _) = broadcast::channel(1024);
        let nav = Navigator::open(&root, &merge_base).await?;
        let github = github::GitHub::new(&root, &branch, spec.pr);
        let agent = jobs::Agent::new(
            &root,
            &project,
            Arc::clone(&store),
            live.clone(),
            Arc::clone(&self.license),
        );
        let (remote, head) =
            tokio::join!(git::origin(&root), git::out(&root, ["rev-parse", "HEAD"]));
        let repo = remote.as_ref().map_or_else(
            || root.display().to_string(),
            |r| format!("{}/{}/{}", r.host, r.owner, r.name).to_lowercase(),
        );
        let origin = remote.as_ref().map(git::Remote::key);
        let main_root = git::main_root(&root).await.unwrap_or_else(|| root.clone());
        let opened = server::Opened {
            id: spec.id.clone(),
            root: root.clone(),
            base: spec.base.clone(),
            branch,
            review: key,
            repo,
            origin,
            main_root,
            port: self.port,
            plugins: Arc::clone(&self.plugins),
            nit: self.nit(),
            pr_review: spec.title.is_some(),
            base_assumed: spec.base_assumed && spec.pr_base.is_none(),
            head,
        };
        let parts = server::Parts {
            intel: server::servers::Servers::new(&self.intel, &root),
            store,
            nav,
            github,
            agent,
            live,
        };
        let mut spec = spec;
        spec.repo = remote.as_ref().map(|r| format!("{}/{}", r.owner, r.name));
        spec.host = remote.map(|r| r.host);
        Ok((Arc::new(AppState::new(opened, parts)), spec))
    }

    /// Stops the plugin commands this review's pages started, once it closes.
    fn cancel_plugins_on_close(open: &Open) {
        let plugins = Arc::clone(&open.state.plugins);
        let mut stopping = open.state.stopping.subscribe();
        let id = open.state.id.clone();
        tokio::spawn(async move {
            let _ = stopping.wait_for(|stopped| *stopped).await;
            plugins.cancel_review(&id);
        });
    }

    /// Notifies you when an AI job or apply run of this review ends: its live events, heard for
    /// as long as the review is open.
    fn notify_ai_of(open: &Open) {
        let mut events = open.state.live.subscribe();
        let nit = Arc::clone(&open.state.nit);
        let (id, label) = (open.spec.id.clone(), {
            let (branch, base) = open.spec.shown();
            open.spec
                .title
                .clone()
                .unwrap_or(format!("{branch} → {base}"))
        });
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(line) => {
                        let Ok(event) = serde_json::from_str::<Value>(&line) else {
                            continue;
                        };
                        let review = crate::notes::Review {
                            id: &id,
                            label: &label,
                        };
                        if let Some(note) = crate::notes::ai_note(&event, review) {
                            (nit.notify)(&note);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    /// Closes the reviews that are idle; says whether the daemon itself is done.
    fn sweep(&self) -> bool {
        // An install you asked for ends first, whether or not its page is still open.
        if nit_lsp::installing() {
            return false;
        }
        let now = Instant::now();
        let after = idle_after(REVIEW_IDLE);
        let closed: Vec<Open> = {
            let mut reviews = lock(&self.reviews);
            let ids: Vec<String> = reviews
                .iter()
                .filter(|(_, o)| {
                    let s = &o.state;
                    idle(
                        *lock(&s.last_used),
                        s.sockets.load(std::sync::atomic::Ordering::SeqCst),
                        s.agent.busy(),
                        now,
                        after,
                    )
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| reviews.remove(id)).collect()
        };
        for o in &closed {
            let _ = o.state.stopping.send(true);
            let (branch, _) = o.spec.shown();
            term::log(
                &term::color::dim(&format!(
                    "○ Closed {} {branch}: nothing asked about it for a while",
                    folder(&o.spec.root)
                )),
                &[],
            );
        }
        if !closed.is_empty() {
            // The states are dropped at the end of this block; pages they held are the allocator's
            // to keep until asked back.
            drop(closed);
            crate::memory::release_pages();
        }
        let keep_running = nit_app::conf::file::ConfigFile::shared()
            .get()
            .config
            .server
            .keep_running;
        done(
            lock(&self.reviews).len(),
            *lock(&self.last_request),
            now,
            idle_after(DAEMON_IDLE),
            stays(
                self.service(),
                keep_running && !nit_app::env::second_copy(),
                self.exe.as_ref().is_none_or(|exe| exe.exists()),
            ),
        )
    }

    /// Stops every review: their pages' connections close, their agents stop, and once those
    /// have (or two seconds have passed) their language servers and any install.
    async fn close_all(&self) {
        let open: Vec<Open> = lock(&self.reviews).drain().map(|(_, o)| o).collect();
        for o in &open {
            let _ = o.state.stopping.send(true);
            o.state.agent.stop();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while open.iter().any(|o| o.state.agent.busy()) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop(open);
        nit_lsp::stop_all();
        crate::memory::release_pages();
    }
}

/// Why a review can't be opened, in its title; the rest goes to the log.
fn cannot_open(e: &anyhow::Error) -> String {
    term::error(e);
    e.downcast_ref::<NitError>().map_or_else(
        || "This review can't be opened".to_owned(),
        |n| n.title.clone(),
    )
}

fn no_such_review() -> server::ApiError {
    server::fail(404, "There's no such review.").code("no_such_review")
}

/// A review that is remembered and can't be opened: why, and what to do, in one line.
fn unavailable(e: &anyhow::Error) -> server::ApiError {
    let title = cannot_open(e);
    let said = e.downcast_ref::<NitError>().map_or_else(
        || title.clone(),
        |n| {
            [Some(format!("{title}.")), n.detail.clone(), n.hint.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ")
        },
    );
    server::fail(410, said).code("review_unavailable")
}

/// The remembered review `id`.
///
/// # Errors
/// A 404 when nit remembers none by that id.
fn spec_or_404(id: &str) -> Result<Spec, server::ApiError> {
    spec::find(id).ok_or_else(no_such_review)
}

fn folder(root: &Path) -> String {
    root.file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned())
}

/// Runs the daemon until it is stopped or idle. A second daemon finds the lock held and leaves;
/// one started to take over after an update (`takeover`) waits for it instead, up to 20 seconds,
/// so it gets the same port and every open tab reconnects.
///
/// # Errors
/// When the data folder, the socket or the port can't be had.
pub async fn run(service: bool, takeover: bool) -> anyhow::Result<()> {
    use std::io::Write;

    nit_app::store::private_data_dir()?;
    let f = files();
    let mut held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&f.lock)?;
    if !hold(&held, takeover).await? {
        return Ok(());
    }
    nit_code::kept::keep(&data_dir().join("facts.redb"), &build());
    nit_repo::kept::keep(&data_dir().join("parts.redb"), &build());
    let socket = listen_on(&f.socket)?;
    let (listener, listener6) = bind_loopbacks(preferred_port()).await?;
    let port = listener.local_addr()?.port();
    let d = Arc::new(Daemon::new(port, service)?);
    // Before any review opens: a nit with none behind it is a new one, with nothing to say changed.
    crate::app::changes::settle(&d.settings, !specs().is_empty());
    held.set_len(0)?;
    writeln!(
        held,
        "{}",
        json!({"pid": std::process::id(), "port": port, "build": d.build})
    )?;
    term::log(
        &format!(
            "{} nit {VERSION} serving on {}{}",
            term::color::green("✓"),
            address(port),
            if service { " (login service)" } else { "" }
        ),
        &[],
    );
    if crate::app::hosts::host() != crate::app::hosts::NAME {
        term::warn(&format!(
            "This system doesn't know {}, so nit is at localhost, where its sign-in cookie goes to every local server. `sudo nit hosts` adds the name.",
            crate::app::hosts::NAME
        ));
    }

    tokio::spawn(socket::listen(Arc::clone(&d), socket));
    start_background(&d, takeover);
    let result = serve_on(listener, listener6, &d).await;
    d.close_all().await;
    let _ = std::fs::remove_file(&f.socket);
    term::log(&term::color::dim("○ Stopped"), &[]);
    // The next server opens it as soon as it has the lock, while this process still exits.
    nit_repo::kept::close();
    drop(held);
    result.map_err(Into::into)
}

/// Takes the daemon's lock: false when another daemon holds it. One taking over after an update
/// waits up to 20 seconds for the old one to let go.
async fn hold(held: &std::fs::File, takeover: bool) -> std::io::Result<bool> {
    let mut waited = 0;
    loop {
        match held.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) if takeover && waited < 200 => {
                waited += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// The daemon's socket, in a folder only you can open, readable only by you.
fn listen_on(path: &Path) -> anyhow::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        private_dir(dir, owner()?)?;
    }
    let _ = std::fs::remove_file(path);
    let socket = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(socket)
}

/// What runs beside the server: updates, review requests, the licence, nit's links, the menu bar,
/// the idle sweep and the signals that stop it.
fn start_background(d: &Arc<Daemon>, takeover: bool) {
    if takeover {
        d.updater.took_over();
    }
    tokio::spawn(update::offer_updates(Arc::clone(d)));
    tokio::spawn(launchpad::notify_review_requests(Arc::clone(d)));
    #[cfg(not(target_os = "macos"))]
    notify::desktop(d);
    tokio::spawn(license::check_license(Arc::clone(&d.license)));
    tokio::task::spawn_blocking(links::tidy);
    // The handler of nit's links on Linux, as nit's app is on a Mac: only for the nit you use,
    // not one with a data folder of its own (a test's, or an agent's).
    #[cfg(not(target_os = "macos"))]
    if !nit_app::env::second_copy() {
        let warn = |e: anyhow::Error| term::warn(&format!("nit's links won't open nit: {e}"));
        match std::env::current_exe().map(|exe| crate::desktop::linux::place(&exe)) {
            Ok(Ok(Some(entry))) => {
                tokio::task::spawn_blocking(move || entry.register().unwrap_or_else(warn));
            }
            Ok(Err(e)) => warn(e),
            Ok(Ok(None)) | Err(_) => {}
        }
    }
    // One icon in the menu bar, and one sender of notifications: a nit with a data folder of its
    // own (a second copy, as a test or an agent runs) puts up neither beside yours, unless told to
    // (`NIT_MENU_BAR=1`, to try them).
    #[cfg(target_os = "macos")]
    if !nit_app::env::second_copy() || nit_app::env::menu_bar() {
        tokio::spawn(menubar::keep(Arc::clone(d)));
    }
    // Settings this nit kept in its database move into config.toml, once.
    let file = nit_app::conf::file::ConfigFile::shared();
    nit_app::conf::migrate::once(file, &d.settings);
    file.write_schema();
    tokio::spawn(stop_when_idle(Arc::clone(d)));
    tokio::spawn(stop_on_signal(Arc::clone(d)));
    tokio::spawn(keep_servers(Arc::clone(&d.intel), d.stopping.subscribe()));
    tokio::spawn(prune_snapshots(d.stopping.subscribe()));
    crate::memory::watch_pressure();
}

/// How often old shadow snapshot repositories are looked for, and how long an unused one is kept.
const SNAPSHOT_SWEEP: Duration = Duration::from_hours(24);
const SNAPSHOT_KEPT: Duration = Duration::from_hours(24 * 30);

/// Prunes snapshot repositories an agent hasn't touched in [`SNAPSHOT_KEPT`], once a day.
async fn prune_snapshots(mut stopping: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(SNAPSHOT_SWEEP);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let removed = tokio::task::spawn_blocking(|| {
                    nit_repo::snapshot::prune(SNAPSHOT_KEPT)
                })
                .await
                .unwrap_or(0);
                if removed > 0 {
                    term::log(
                        &term::color::dim(&format!("○ Removed {removed} old snapshots")),
                        &[],
                    );
                }
            }
            changed = stopping.changed() => {
                if changed.is_err() || *stopping.borrow() {
                    return;
                }
            }
        }
    }
}

/// How long a language server runs after the last question needed it before it is stopped.
const LSP_IDLE: Duration = Duration::from_mins(10);
/// How often idle language servers are looked for.
const LSP_SWEEP: Duration = Duration::from_secs(60);

/// Stops a checkout's language servers once no question has needed them for [`LSP_IDLE`].
async fn keep_servers(pool: Arc<server::servers::Pool>, mut stopping: watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(LSP_SWEEP);
    loop {
        tokio::select! {
            _ = tick.tick() => pool.stop_idle(LSP_IDLE).await,
            changed = stopping.changed() => {
                if changed.is_err() || *stopping.borrow() {
                    return;
                }
            }
        }
    }
}

/// Stops the daemon once [`Daemon::sweep`] finds nothing left to keep it.
async fn stop_when_idle(d: Arc<Daemon>) {
    let every = idle_after(REVIEW_IDLE)
        .min(idle_after(DAEMON_IDLE))
        .div_f32(4.0)
        .clamp(Duration::from_millis(250), Duration::from_secs(30));
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        if d.sweep() {
            term::log(
                &term::color::dim("○ Stopping: no review open and nothing asked for a while"),
                &[],
            );
            let _ = d.stopping.send(true);
            return;
        }
    }
}

/// Stops the daemon on Ctrl-C or `SIGTERM`.
async fn stop_on_signal(d: Arc<Daemon>) {
    let mut term_signal =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        Some(()) = async { match term_signal.as_mut() { Some(s) => s.recv().await, None => std::future::pending().await } } => {}
    }
    let _ = d.stopping.send(true);
}

/// Serves on the port until the daemon stops: pages are told to close, and a connection that
/// never ends holds the port only [`STOP_WITHIN`] longer.
async fn serve_on(
    listener: tokio::net::TcpListener,
    listener6: Option<tokio::net::TcpListener>,
    d: &Arc<Daemon>,
) -> std::io::Result<()> {
    let served = serve(listener, listener6, d);
    // Pages hold their connections open; once they are told to close, serving ends.
    let closing = Arc::clone(d);
    let mut stop = d.stopping.subscribe();
    tokio::spawn(async move {
        let _ = stop.wait_for(|stop| *stop).await;
        closing.close_all().await;
    });
    tokio::select! {
        result = served => result,
        () = until_stopped(d) => Ok(()),
    }
}

/// Ends [`STOP_WITHIN`] after the daemon is told to stop: the next nit waits for the port only so
/// long.
async fn until_stopped(d: &Daemon) {
    let mut stop = d.stopping.subscribe();
    let _ = stop.wait_for(|stop| *stop).await;
    tokio::time::sleep(STOP_WITHIN).await;
}

/// One port on both loopbacks: `preferred` when it is free on both, else one that is. A browser
/// may try `::1` first, and another server there would get nit's cookie. Only a system without
/// IPv6 is served on `127.0.0.1` alone.
async fn bind_loopbacks(
    preferred: u16,
) -> std::io::Result<(tokio::net::TcpListener, Option<tokio::net::TcpListener>)> {
    use tokio::net::TcpListener;
    let mut want = preferred;
    for _ in 0..20 {
        let four = match TcpListener::bind(("127.0.0.1", want)).await {
            Ok(l) => l,
            Err(_) if want != 0 => TcpListener::bind(("127.0.0.1", 0)).await?,
            Err(e) => return Err(e),
        };
        let port = four.local_addr()?.port();
        match TcpListener::bind(("::1", port)).await {
            Ok(six) => return Ok((four, Some(six))),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => want = 0,
            Err(_) => return Ok((four, None)),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        "no port is free on both 127.0.0.1 and ::1",
    ))
}

/// Serves on `127.0.0.1` and, when there is one, `::1` until the daemon stops.
async fn serve(
    listener: tokio::net::TcpListener,
    listener6: Option<tokio::net::TcpListener>,
    d: &Arc<Daemon>,
) -> std::io::Result<()> {
    let (mut stopped, mut stopped6) = (d.stopping.subscribe(), d.stopping.subscribe());
    let app = routes::router(Arc::clone(d));
    let served4 = axum::serve(listener, app.clone()).with_graceful_shutdown(async move {
        let _ = stopped.wait_for(|stop| *stop).await;
    });
    let served6 = async move {
        match listener6 {
            Some(l) => {
                axum::serve(l, app)
                    .with_graceful_shutdown(async move {
                        let _ = stopped6.wait_for(|stop| *stop).await;
                    })
                    .await
            }
            None => Ok(()),
        }
    };
    let (four, six) = tokio::join!(served4, served6);
    four.and(six)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_is_never_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secret");
        let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        write_private(&file, "one").unwrap();
        assert_eq!(mode(), 0o600);
        // One left readable by an older nit is closed off as it is written again.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&file, "two").unwrap();
        assert_eq!(mode(), 0o600);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
    }

    #[tokio::test]
    async fn a_port_taken_on_ipv6_loopback_is_passed_over() {
        let Ok(theirs) = tokio::net::TcpListener::bind(("::1", 0)).await else {
            return; // No IPv6 here.
        };
        let taken = theirs.local_addr().unwrap().port();
        let (four, six) = bind_loopbacks(taken).await.unwrap();
        let port = four.local_addr().unwrap().port();
        assert_ne!(port, taken);
        assert_eq!(six.unwrap().local_addr().unwrap().port(), port);
    }

    #[test]
    fn a_review_is_idle_only_when_nothing_uses_it_for_long_enough() {
        let after = Duration::from_secs(60);
        let then = Instant::now();
        let later = then + after;
        assert!(idle(then, 0, false, later, after));
        assert!(!idle(then, 0, false, then + Duration::from_secs(59), after));
        // A connected page or a running AI job keeps it open however long it's been.
        assert!(!idle(then, 1, false, later, after));
        assert!(!idle(then, 0, true, later, after));
    }

    #[test]
    fn the_daemon_stays_until_stopped_unless_told_not_to_or_its_nit_is_gone() {
        assert!(stays(false, true, true));
        assert!(!stays(false, false, true));
        assert!(stays(true, false, true));
        // Uninstalled under it: no icon is left behind for good.
        assert!(!stays(true, true, false));
    }

    #[test]
    fn the_daemon_is_done_with_no_review_open_and_nothing_asked_unless_it_stays() {
        let after = Duration::from_secs(60);
        let then = Instant::now();
        let later = then + after;
        assert!(done(0, then, later, after, false));
        assert!(!done(1, then, later, after, false));
        assert!(!done(0, then, then + Duration::from_secs(59), after, false));
        assert!(!done(0, then, later, after, true));
    }
}
