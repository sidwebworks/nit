//! One nit for every review. The daemon serves each open review under `/r/<id>/` and the
//! Launchpad at `/`, and listens on a local socket beside a held lock file for the CLI
//! (`client.rs`), one JSON line asked and one answered per connection.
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

#[cfg(target_os = "macos")]
pub mod app_bundle;
mod launchpad;
mod license;
#[cfg(target_os = "macos")]
mod menubar;
pub mod notify;
mod routes;
mod settings;
mod socket;
mod spec;
mod update;

pub use spec::{review_id, specs, Spec};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use axum::http::header;
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, watch};

use crate::app::VERSION;
use crate::server::{self, AppState, Shared};
use nit_ai::jobs;
use nit_app::store::{data_dir, Store};
use nit_app::sync::lock;
use nit_app::term;
use nit_app::types::now_ms;
use nit_code::navigate::Navigator;
use nit_repo::{git, github};

/// The port the daemon serves on, unless `NIT_PORT` says another or this one is taken.
/// LGTM on a phone keypad, and below the ports a system hands out for outgoing connections.
pub const DEFAULT_PORT: u16 = 5486;
const REVIEW_IDLE: Duration = Duration::from_mins(15);
const DAEMON_IDLE: Duration = Duration::from_mins(10);
/// How long a daemon that is stopping waits for its connections to end.
const STOP_WITHIN: Duration = Duration::from_secs(5);
const LINK_TTL: Duration = Duration::from_secs(120);
/// How many recent reviews are remembered for reopening and for the Launchpad.
const REMEMBERED: usize = 50;

/// nit's address as it prints and opens it: a name of its own under `localhost` where this
/// system knows it, plain `localhost` where it doesn't (`app::hosts`). Signing in happens on
/// this host only. A cookie ignores ports, so one set at plain `localhost` goes to every server
/// there; one at nit's own name goes to nit alone. nit listens on both loopbacks (`127.0.0.1`
/// and `::1`), whichever the name reaches first, and a page opened at another of its names is
/// sent on to here.
#[must_use]
pub fn address(port: u16) -> String {
    format!("http://{}:{port}", crate::app::hosts::host())
}

/// nit's address for a program (an agent, `nit mcp`): the loopback itself, since not every
/// resolver outside a browser knows `*.localhost`. Nothing is signed in here by cookie.
#[must_use]
pub fn loopback(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// A path and its query as one value in another query.
fn in_query(to: &str) -> String {
    to.replace('%', "%25")
        .replace('&', "%26")
        .replace('#', "%23")
        .replace('+', "%2B")
}

/// The daemon's files, all in nit's data folder.
pub struct Files {
    pub lock: PathBuf,
    pub socket: PathBuf,
    pub log: PathBuf,
}

#[must_use]
pub fn files() -> Files {
    let dir = data_dir();
    let mut socket = dir.join("daemon.sock");
    // A socket's path has a short limit (104 bytes on macOS): a long data folder's goes in your
    // runtime folder, or a folder of nit's own in the temporary one, named for it. Both are
    // yours alone: a socket in a folder anyone can write to could be put there by anyone.
    if socket.as_os_str().len() > 100 {
        let name = format!("nit-{}", review_id(&dir, ""));
        socket = match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
            Some(run) => PathBuf::from(run).join(format!("{name}.sock")),
            None => std::env::temp_dir().join(name).join("daemon.sock"),
        };
    }
    Files {
        lock: dir.join("daemon.lock"),
        socket,
        log: dir.join("nit.log"),
    }
}

/// Whose nit files are: whoever owns nit's data folder.
fn owner() -> std::io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata(data_dir())?.uid())
}

fn not_yours(path: &Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!("{} isn't yours alone", path.display()),
    )
}

/// Makes `dir`, the socket's folder, only you can enter; one already there must be yours and
/// closed to everyone else.
fn private_dir(dir: &Path, owner: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let m = std::fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != owner || m.mode() & 0o077 != 0 {
        return Err(not_yours(dir));
    }
    Ok(())
}

/// The daemon's socket, once it is known to be one you made: a client asks nothing of another
/// user's.
///
/// # Errors
/// When there is no socket, or it is someone else's.
pub fn socket() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let socket = files().socket;
    if std::fs::symlink_metadata(&socket)?.uid() != owner()? {
        return Err(not_yours(&socket));
    }
    Ok(socket)
}

/// Which nit this is: its version and when its binary was written, so a client and a daemon
/// from different builds (after `nit update`, or a rebuild from source) know to restart. Read
/// once: a binary replaced while this nit runs doesn't change what this nit is.
#[must_use]
pub fn build() -> String {
    static BUILD: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let written = std::env::current_exe()
            .and_then(std::fs::metadata)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        format!("{VERSION}+{written}")
    });
    BUILD.clone()
}

fn idle_after(default: Duration) -> Duration {
    std::env::var("NIT_IDLE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map_or(default, Duration::from_secs)
}

/// Whether a review may be closed: nothing asked about it for `after`, no page connected, no AI
/// work running.
#[must_use]
pub fn idle(last_used: Instant, pages: usize, busy: bool, now: Instant, after: Duration) -> bool {
    pages == 0 && !busy && now.saturating_duration_since(last_used) >= after
}

/// The scheme nit's Mac app opens at (`nit://start`), where that app is: a page starts nit with it
/// once nit has stopped.
#[must_use]
pub fn app_scheme() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    return app_bundle::installed().then(app_bundle::scheme);
    #[cfg(not(target_os = "macos"))]
    None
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

/// A nit with a data folder of its own, beside yours: a test's, or an agent's. Nobody would stop
/// it, so it doesn't keep running.
#[must_use]
pub fn second_copy() -> bool {
    std::env::var_os("NIT_DATA_DIR").is_some() || std::env::var_os("NIT_IDLE_SECS").is_some()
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
    opening: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The language server per checkout, shared by its reviews while any is open.
    intel: Arc<server::servers::Pool>,
    last_request: Mutex<Instant>,
    pub stopping: watch::Sender<bool>,
    /// The shared settings, for the Launchpad's page.
    settings: Store,
    /// Community or Pro: the AI jobs layer of every review asks it.
    pub license: Arc<nit_app::license::License>,
    waiting: tokio::sync::Mutex<Option<(Instant, Value)>>,
    /// Every notification nit shows on your device goes through it (`notify.rs`).
    pub notifier: notify::Notifier,
}

/// The daemon of this process, once it serves: what a review's own tasks (its poller, its AI
/// jobs) notify through.
static THIS: Mutex<Weak<Daemon>> = Mutex::new(Weak::new());

/// Shows a notification through this process's daemon (`Daemon::notify`); nothing before it
/// serves.
pub fn notify(note: &notify::Note) -> bool {
    lock(&THIS).upgrade().is_some_and(|d| d.notify(note))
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

impl Daemon {
    /// # Errors
    /// When the data folder or the database can't be opened.
    pub fn new(port: u16, service: bool) -> anyhow::Result<Self> {
        Ok(Self {
            port,
            build: build(),
            service: AtomicBool::new(service),
            exe: std::env::current_exe().ok(),
            secret: secret()?,
            links: Mutex::new(HashMap::new()),
            reviews: Mutex::new(HashMap::new()),
            opening: Mutex::new(HashMap::new()),
            intel: Arc::default(),
            last_request: Mutex::new(Instant::now()),
            stopping: watch::Sender::new(false),
            settings: Store::open("")?,
            license: Arc::new(nit_app::license::License::new(Arc::new(Store::open("")?))),
            waiting: tokio::sync::Mutex::new(None),
            notifier: notify::Notifier::new(
                Store::open("")?,
                // An open tab shows what the system can't: every page hears it on its live
                // connection, as it hears the update offer.
                Box::new(|n: &notify::Note| {
                    nit_app::upgrade::publish(
                        &nit_app::types::LiveEvent::Notify {
                            title: n.title.clone(),
                            body: n.body.clone(),
                            to: n.to.clone(),
                        },
                        false,
                    );
                }),
            ),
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
    pub fn notify(&self, note: &notify::Note) -> bool {
        let settings = nit_app::conf::ConfigFile::shared()
            .get()
            .config
            .notifications
            .clone();
        self.notifier.send(note, &settings)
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
        let this = Arc::clone(lock(&self.opening).entry(spec.id.clone()).or_default());
        let opened = {
            let _one = this.lock().await;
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
        };
        drop(this);
        // Only the map holds a lock nobody is waiting on.
        lock(&self.opening).retain(|_, l| Arc::strong_count(l) > 1);
        opened
    }

    /// The review `id`, opened again when it was closed. `None` when no review has that id.
    pub async fn review(&self, id: &str) -> Option<anyhow::Result<Open>> {
        if let Some(open) = lock(&self.reviews).get(id).cloned() {
            return Some(Ok(open));
        }
        let spec = specs().into_iter().find(|s| s.id == id)?;
        Some(self.open(spec).await)
    }

    async fn load(&self, spec: Spec) -> anyhow::Result<Open> {
        let root = spec.root.clone();
        if !root.is_dir() {
            return Err(term::explained(
                "This review's folder is gone",
                Some(format!("{} isn't there anymore.", term::tilde(&root))),
                "Open the review again with nit, from the repository.",
            ));
        }
        let branch = git::current_branch(&root).await;
        let mut spec = spec.on_branch(&branch);
        let Some(merge_base) = git::merge_base(&root, &spec.base).await else {
            return Err(term::explained(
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
        github.warm();
        let agent = jobs::Agent::new(
            &root,
            &project,
            Arc::clone(&store),
            live.clone(),
            Arc::clone(&self.license),
        );
        let state = Arc::new(AppState::new(
            spec.id.clone(),
            server::servers::Servers::new(&self.intel, &root),
            root.clone(),
            spec.base.clone(),
            branch.clone(),
            key.clone(),
            store,
            nav,
            github,
            agent,
            live,
        ));
        let _ = state.port.set(self.port);
        state
            .pr_review
            .store(spec.title.is_some(), std::sync::atomic::Ordering::SeqCst);
        state.base_assumed.store(
            spec.base_assumed && spec.pr_base.is_none(),
            std::sync::atomic::Ordering::SeqCst,
        );
        *lock(&state.opened_head) = git::out(&root, ["rev-parse", "HEAD"]).await;
        crate::watch::watch_local(&state);
        server::watch_settings(Arc::downgrade(&state));
        let remote = git::origin(&root).await;
        let _ = state.repo.set(remote.as_ref().map_or_else(
            || root.display().to_string(),
            |r| format!("{}/{}/{}", r.host, r.owner, r.name).to_lowercase(),
        ));
        state.migrate_intel();
        // The page asks what the change can break as soon as it shows a file, and an agent
        // asks first of all: worked out now, the answer is there (or under way) when they do.
        let warm = Arc::clone(&state);
        tokio::spawn(async move {
            let patch = warm.patch(false).await;
            warm.nav.impact(&patch).await;
            // And its rating, kept for the Launchpad.
            server::rated(&warm).await;
        });
        spec.key = key;
        spec.branch = branch;
        spec.repo = remote.as_ref().map(|r| format!("{}/{}", r.owner, r.name));
        spec.host = remote.map(|r| r.host);
        spec.opened_at = now_ms();
        spec.archived_at = None; // opened again: back on the Launchpad
        spec::remember(&spec);
        let (branch, base) = spec.shown();
        term::log(
            &format!(
                "{} Opened {} {}",
                term::color::green("●"),
                folder(&root),
                term::color::dim(&format!("{branch} → {base} · /r/{}/", spec.id))
            ),
            &[],
        );
        let open = Open {
            router: server::router(Arc::clone(&state)),
            state,
            spec,
        };
        lock(&self.reviews).insert(open.spec.id.clone(), open.clone());
        Self::notify_ai_of(&open);
        Ok(open)
    }

    /// Notifies you when an AI job or apply run of this review ends: its live events, heard for
    /// as long as the review is open.
    fn notify_ai_of(open: &Open) {
        let mut events = open.state.live.subscribe();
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
                        let review = notify::Review {
                            id: &id,
                            label: &label,
                        };
                        if let Some(note) = notify::ai_note(&event, review) {
                            notify(&note);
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
        let keep_running = nit_app::conf::ConfigFile::shared()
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
                keep_running && !second_copy(),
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
    }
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
#[allow(clippy::too_many_lines, reason = "the daemon's start, step by step")]
pub async fn run(service: bool, takeover: bool) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    nit_app::store::private_data_dir()?;
    let f = files();
    let mut held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&f.lock)?;
    let mut waited = 0;
    loop {
        match held.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if takeover && waited < 200 => {
                waited += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    nit_code::kept::keep(&data_dir().join("facts.redb"), &build());
    if let Some(dir) = f.socket.parent() {
        private_dir(dir, owner()?)?;
    }
    let _ = std::fs::remove_file(&f.socket);
    let socket = tokio::net::UnixListener::bind(&f.socket)?;
    std::fs::set_permissions(&f.socket, std::fs::Permissions::from_mode(0o600))?;
    let preferred: u16 = std::env::var("NIT_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let (listener, listener6) = bind_loopbacks(preferred).await?;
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
    *lock(&THIS) = Arc::downgrade(&d);
    if takeover {
        update::took_over();
    }
    tokio::spawn(update::offer_updates(Arc::clone(&d)));
    tokio::spawn(launchpad::notify_review_requests(Arc::clone(&d)));
    #[cfg(not(target_os = "macos"))]
    notify::desktop(&d);
    tokio::spawn(license::check_license(Arc::clone(&d.license)));
    // One icon in the menu bar, and one sender of notifications: a nit with a data folder of its
    // own (a second copy, as a test or an agent runs) puts up neither beside yours, unless told to
    // (`NIT_MENU_BAR=1`, to try them).
    #[cfg(target_os = "macos")]
    if std::env::var_os("NIT_DATA_DIR").is_none()
        || std::env::var("NIT_MENU_BAR").as_deref() == Ok("1")
    {
        tokio::spawn(menubar::keep(Arc::clone(&d)));
    }
    // Settings this nit kept in its database move into config.toml, once.
    let file = nit_app::conf::ConfigFile::shared();
    nit_app::conf::migrate(file, &d.settings);
    file.write_schema();
    let sweeper = Arc::clone(&d);
    tokio::spawn(async move {
        let every = idle_after(REVIEW_IDLE)
            .min(idle_after(DAEMON_IDLE))
            .div_f32(4.0)
            .clamp(Duration::from_millis(250), Duration::from_secs(30));
        let mut tick = tokio::time::interval(every);
        loop {
            tick.tick().await;
            if sweeper.sweep() {
                term::log(
                    &term::color::dim("○ Stopping: no review open and nothing asked for a while"),
                    &[],
                );
                let _ = sweeper.stopping.send(true);
                return;
            }
        }
    });
    let signals = Arc::clone(&d);
    tokio::spawn(async move {
        let mut term_signal =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            Some(()) = async { match term_signal.as_mut() { Some(s) => s.recv().await, None => std::future::pending().await } } => {}
        }
        let _ = signals.stopping.send(true);
    });

    let served = serve(listener, listener6, &d);
    // Pages hold their connections open; once they are told to close, serving ends.
    let closing = Arc::clone(&d);
    let mut stop = d.stopping.subscribe();
    tokio::spawn(async move {
        let _ = stop.wait_for(|stop| *stop).await;
        closing.close_all().await;
    });
    // A connection that never ends holds the port only so long: the next nit waits for it.
    let mut stop = d.stopping.subscribe();
    let overdue = async move {
        let _ = stop.wait_for(|stop| *stop).await;
        tokio::time::sleep(STOP_WITHIN).await;
    };
    let result = tokio::select! {
        result = served => result,
        () = overdue => Ok(()),
    };
    d.close_all().await;
    let _ = std::fs::remove_file(&f.socket);
    term::log(&term::color::dim("○ Stopped"), &[]);
    drop(held);
    result.map_err(Into::into)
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

    #[test]
    fn the_sockets_folder_is_yours_alone_or_refused() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let me = std::fs::metadata(tmp.path()).unwrap().uid();
        let dir = tmp.path().join("nit-abc");
        private_dir(&dir, me).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        private_dir(&dir, me).unwrap();
        // One someone else could enter, or someone else's, is not used.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&dir, me).is_err());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(private_dir(&dir, me + 1).is_err());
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
