//! A language server as a [`CodeIntel`] provider, on `async-lsp`. Its rules come from how other
//! review tools' language-server support went wrong:
//!
//! - It starts on the first question, never at start-up, in the background: a question waits
//!   for the start only up to its own deadline. Every question has a deadline: past it the
//!   request is cancelled (`$/cancelRequest`) and the caller falls back.
//! - "Not ready" is an answer of its own: an empty answer while the server reports progress is
//!   never taken to mean "nothing found".
//! - It answers the server's own requests (configuration, capability registration, progress
//!   tokens, workspace folders), or the server would stall.
//! - Columns are converted between nit's UTF-16 and whatever encoding the server chose.
//! - Each file is opened once, with the text on disk, changed when the disk changes, and closed
//!   when it falls out of the open set; paths and URIs are normalised the same way both ways.
//! - A server that dies is restarted with backoff, a few times at most; a new checkout (`HEAD`
//!   moved) restarts it; it and its children are killed when the review ends.

mod adapters;
pub mod code_intel;
mod declared;
mod install;
pub mod outside;

pub use adapters::{
    adapters, cpp, csharp, go, java, php, python, ruby, rust, typescript, Adapter, Command,
};
pub use declared::{Declared, Server};
pub use install::installing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use async_lsp::router::Router;
use async_lsp::{MainLoop, ServerSocket};
use async_trait::async_trait;
use lsp_types as lsp;
use lsp_types::notification as note;
use lsp_types::request as req;
use rustix::process::{kill_process_group, Pid, Signal};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::code_intel::{Answer, CodeIntel, IntelProbe, OutlineSymbol, Place, Source};

/// How long a question may take before nit answers it another way.
const DEADLINE: Duration = Duration::from_secs(2);
/// Starting a server and loading its project may take longer than one question.
const START_DEADLINE: Duration = Duration::from_secs(20);
/// How long a program may take to print its version.
const VERSION_DEADLINE: Duration = Duration::from_secs(5);
/// Files kept open in the server at once.
const OPEN_FILES: usize = 64;
/// Restarts after a crash before the server is left off for the review.
const RESTARTS: u32 = 3;

/// A started server's pipes and what keeps it alive: dropping `guard` stops it.
pub struct Connection {
    pub reader: Box<dyn AsyncRead + Unpin + Send>,
    pub writer: Box<dyn AsyncWrite + Unpin + Send>,
    pub guard: Box<dyn Send + Sync>,
}

/// Starts a server for a checkout: the real one spawns a process, tests replay a transcript.
pub type Connect = Arc<dyn Fn(&Command, &Path) -> std::io::Result<Connection> + Send + Sync>;

/// The real thing: the server in a process group of its own (so its children go with it), its
/// stderr drained so it never blocks writing to it.
#[must_use]
pub fn spawn() -> Connect {
    Arc::new(|command, root| {
        use process_wrap::tokio::{KillOnDrop, ProcessGroup, TokioCommandWrap};
        let mut wrapped = TokioCommandWrap::with_new(&command.program, |c| {
            c.args(&command.args)
                .envs(command.env.iter().map(|(k, v)| (k, v)))
                .current_dir(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        });
        wrapped.wrap(ProcessGroup::leader()).wrap(KillOnDrop);
        let mut child = wrapped.spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (
            child.stdin().take(),
            child.stdout().take(),
            child.stderr().take(),
        ) else {
            return Err(std::io::Error::other("the server's pipes did not open"));
        };
        tokio::spawn(async move {
            let mut stderr = stderr;
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
        let pid = child.id();
        if let Some(pid) = pid {
            lock(&RUNNING).push(pid);
        }
        Ok(Connection {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            guard: Box::new(Killed {
                child: Mutex::new(child),
                pid,
            }),
        })
    })
}

/// Kills the server's whole process group when dropped, waiting for nothing.
struct Killed {
    child: Mutex<Box<dyn process_wrap::tokio::TokioChildWrapper>>,
    pid: Option<u32>,
}

impl Drop for Killed {
    fn drop(&mut self) {
        // Already gone is fine: there is nothing left to stop.
        let _ = lock(&self.child).start_kill();
        if let Some(pid) = self.pid {
            forget(pid);
        }
    }
}

/// Servers and installs running anywhere in this process, so a nit that exits without unwinding
/// (a key press, a restart) still stops them.
static RUNNING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn forget(pid: u32) {
    lock(&RUNNING).retain(|p| *p != pid);
}

/// Kills every language server and install this nit started, and their children: called on the
/// way out.
pub fn stop_all() {
    for pid in std::mem::take(&mut *lock(&RUNNING)) {
        kill_group(pid);
    }
}

/// Kills the process group `pid` leads: its children (tsserver's, say) go with it. Never through
/// the `kill` program: Ubuntu 24.04's reads only the first digit of `kill -KILL -167`, and `-1` is
/// everything you are running.
fn kill_group(pid: u32) {
    if let Some(group) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(group, Signal::KILL);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How the server counts columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    fn of(kind: Option<&lsp::PositionEncodingKind>) -> Self {
        match kind.map(lsp::PositionEncodingKind::as_str) {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            // The protocol's default.
            _ => Self::Utf16,
        }
    }

    /// A UTF-16 column of `line` in this encoding.
    fn utf16_to_here(self, line: &str, col: u32) -> u32 {
        let mut units = 0;
        let mut out = 0;
        for ch in line.chars() {
            if units >= col {
                break;
            }
            units += u32::try_from(ch.len_utf16()).unwrap_or(1);
            out += self.width(ch);
        }
        out
    }

    /// This encoding's column of `line` in UTF-16.
    fn here_to_utf16(self, line: &str, col: u32) -> u32 {
        let mut here = 0;
        let mut units = 0;
        for ch in line.chars() {
            if here >= col {
                break;
            }
            here += self.width(ch);
            units += u32::try_from(ch.len_utf16()).unwrap_or(1);
        }
        units
    }

    fn width(self, ch: char) -> u32 {
        u32::try_from(match self {
            Self::Utf8 => ch.len_utf8(),
            Self::Utf16 => ch.len_utf16(),
            Self::Utf32 => 1,
        })
        .unwrap_or(1)
    }
}

/// What the server's own requests and notifications change.
#[derive(Default)]
struct Heard {
    /// Progress tokens begun and not yet ended: the server is busy loading.
    working: HashSet<String>,
    /// How many progresses have begun: one that began and ended during a question still counts.
    begun: u64,
    /// The errors it last published for each file: the document version they are for, when
    /// they came, and the errors.
    diagnostics: HashMap<lsp::Url, (Option<i32>, std::time::Instant, Vec<lsp::Diagnostic>)>,
}

/// An error a language server reports in a file of the checkout. Lines are 1-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub line: u32,
    pub message: String,
    /// The server's code for it (TypeScript's `2307` for a module it can't find).
    pub code: Option<String>,
}

/// The errors in the files asked about, and the files the server said nothing on in time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems {
    pub errors: Vec<Problem>,
    pub unanswered: Vec<String>,
    /// What the server said when it couldn't answer, the first time.
    pub failed: Option<String>,
}

/// Each open file's version and text hash, and the order they were opened in, by its URI: one
/// file reached by two paths (a symlink) is one document.
type OpenFiles = (HashMap<lsp::Url, (i32, u64)>, VecDeque<lsp::Url>);

/// One running server.
struct Running {
    socket: ServerSocket,
    heard: Arc<Mutex<Heard>>,
    capabilities: lsp::ServerCapabilities,
    encoding: Encoding,
    /// The next request id the main loop will give: ids go out in the order requests start.
    next_id: Mutex<i32>,
    /// Open files: version and a hash of the text the server has.
    open: Mutex<OpenFiles>,
    /// The commit it was started on.
    head: String,
    /// Set when its main loop ends: the server is gone.
    gone: Arc<std::sync::atomic::AtomicBool>,
    _main_loop: AbortOnDrop,
    _guard: Box<dyn Send + Sync>,
}

/// Ends a task when its owner goes.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A language server for one checkout, started on the first question.
pub struct Lsp {
    adapter: Server,
    root: PathBuf,
    connect: Connect,
    head: ReadHead,
    /// Shared with a start running in the background, which leaves its server here.
    state: Arc<tokio::sync::Mutex<State>>,
    /// The server program's version, asked once.
    version: tokio::sync::OnceCell<Option<String>>,
}

/// What a language server is doing, as [`Lsp::status`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// No server program for this checkout.
    NotInstalled,
    /// None yet: the command that installs one is running.
    Installing,
    /// Installed, not started: it starts on the first question about a file it serves.
    Idle,
    Starting,
    /// Running and loading the project: answers wait or come from nit's own reading.
    Loading,
    Ready,
    /// It stopped and starts again after a pause.
    Restarting,
    /// Off for this review, and why.
    Off(String),
}

impl Phase {
    /// Whether there is a server program for this checkout.
    #[must_use]
    pub fn has_program(&self) -> bool {
        !matches!(self, Self::NotInstalled | Self::Installing)
    }

    /// The state in one word, for the page.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::NotInstalled => "not-installed",
            Self::Installing => "installing",
            Self::Idle => "idle",
            Self::Starting => "starting",
            Self::Loading => "loading",
            Self::Ready => "ready",
            Self::Restarting => "restarting",
            Self::Off(_) => "off",
        }
    }
}

/// A language server's state, its program and version, and the extensions it serves.
#[derive(Debug, Clone)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub phase: Phase,
    /// The program that serves (or would serve) this checkout.
    pub program: Option<PathBuf>,
    pub version: Option<String>,
    /// Why it is off, or how to install one.
    pub note: Option<String>,
    /// When none is installed, just the command that installs one.
    pub install: Option<&'static str>,
    /// When none is installed, why the last try at installing one failed.
    pub install_failed: Option<String>,
    /// What turning it on lets run, if anything beyond reading files.
    pub caution: Option<&'static str>,
}

#[derive(Default)]
struct State {
    running: Option<Arc<Running>>,
    restarts: u32,
    retry_at: Option<Instant>,
    /// Why it is off for this review, once it has failed for good.
    off: Option<String>,
    /// A start running in the background.
    starting: Option<Starting>,
}

/// A start running in the background: `done` closes when it ends, and dropping it (the server
/// turned off, the review over) ends the start.
struct Starting {
    id: u64,
    done: tokio::sync::watch::Receiver<()>,
    _task: AbortOnDrop,
}

impl State {
    /// A server that stopped, or took too long to start: tried again after `wait`, or, after
    /// [`RESTARTS`] tries, left off for the review with `why`.
    fn stopped(&mut self, why: String, wait: Duration) -> Answer<()> {
        self.restarts += 1;
        self.running = None;
        if self.restarts > RESTARTS {
            self.off = Some(why.clone());
            return Answer::Unavailable(why);
        }
        self.retry_at = Some(Instant::now() + wait);
        Answer::NotReady
    }
}

impl Lsp {
    #[must_use]
    pub fn new(adapter: impl Into<Server>, root: &Path) -> Self {
        Self::with_connect(adapter, root, spawn())
    }

    #[must_use]
    pub fn with_connect(adapter: impl Into<Server>, root: &Path, connect: Connect) -> Self {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
        Self {
            adapter: adapter.into(),
            root,
            connect,
            head: Arc::new(|root| Box::pin(head(root))),
            state: Arc::default(),
            version: tokio::sync::OnceCell::new(),
        }
    }

    /// Reads the checked-out commit with `head` instead of starting git for it.
    #[must_use]
    pub fn reading_head(mut self, head: ReadHead) -> Self {
        self.head = head;
        self
    }

    /// What the server is doing, without starting it or waiting on it: for the page's status
    /// line. Its version is asked of the program once (`--version`), never of a server.
    pub async fn status(&self) -> Status {
        use std::sync::atomic::Ordering;
        let program = self.adapter.find(&self.root).into_iter().next();
        let phase = if program.is_none() && install::running(self.adapter.id()) {
            Phase::Installing
        } else if program.is_none() {
            Phase::NotInstalled
        } else {
            // A question holds the lock only to check the server: a start runs without it.
            let state = self.state.lock().await;
            match (&state.off, &state.running) {
                (Some(why), _) => Phase::Off(why.clone()),
                (None, Some(running)) if running.gone.load(Ordering::SeqCst) => Phase::Restarting,
                (None, Some(running)) if running.loading().0 => Phase::Loading,
                (None, Some(_)) => Phase::Ready,
                (None, None) if state.starting.is_some() => Phase::Starting,
                (None, None) if state.retry_at.is_some_and(|at| Instant::now() < at) => {
                    Phase::Restarting
                }
                (None, None) => Phase::Idle,
            }
        };
        // A program in the checkout runs only once the reviewer has turned its server on, which
        // a server that has started (or tried to) shows.
        let version = match &program {
            _ if !self.adapter.says_version() => None,
            Some(command) if phase != Phase::Idle || !self.inside(&command.program) => self
                .version
                .get_or_init(|| version_of(command, &self.root))
                .await
                .clone(),
            _ => self.version.get().cloned().flatten(),
        };
        let note = match &phase {
            Phase::NotInstalled => Some(self.adapter.missing(&self.root)),
            Phase::Off(why) => Some(why.clone()),
            _ => None,
        };
        let install = self
            .adapter
            .install_command()
            .filter(|_| phase == Phase::NotInstalled);
        let install_failed = install::failure(self.adapter.id());
        Status {
            install,
            install_failed: install_failed.filter(|_| phase == Phase::NotInstalled),
            caution: self.adapter.caution(),
            id: self.adapter.id().to_owned(),
            name: self.adapter.name().to_owned(),
            extensions: self.adapter.extensions(),
            phase,
            program: program.map(|c| c.program),
            version,
            note,
        }
    }

    fn inside(&self, program: &Path) -> bool {
        std::fs::canonicalize(program)
            .unwrap_or_else(|_| program.to_owned())
            .starts_with(&self.root)
    }

    /// Whether this server would be asked about `path` at all.
    #[must_use]
    pub fn serves(&self, path: &str) -> bool {
        self.adapter.language_of(path).is_some()
    }

    /// Which server this is (`typescript`, `go`, or the id you declared it under).
    #[must_use]
    pub fn id(&self) -> &str {
        self.adapter.id()
    }

    /// Whether it runs `server` as declared now: a config.toml edited since says otherwise.
    #[must_use]
    pub fn runs(&self, server: &Server) -> bool {
        self.adapter.same(server)
    }

    /// Starts the command that installs this server; the status says how it goes, and `ended`
    /// hears why it failed, or nothing. Only when the reviewer asks for it. False when it is
    /// being installed already.
    ///
    /// # Errors
    /// When nit has no command for it: a server you declared.
    pub fn install(
        &self,
        ended: impl FnOnce(Option<&str>) + Send + 'static,
    ) -> Result<bool, String> {
        self.adapter.install(&self.root, ended)
    }

    /// Whether it would answer if asked: there is a program to run, and it isn't off for this
    /// review.
    pub async fn usable(&self) -> bool {
        let state = self.state.lock().await;
        state.running.is_some()
            || (state.off.is_none() && !self.adapter.find(&self.root).is_empty())
    }

    /// Stops the server, if it runs or starts, and forgets why it was off: turned off for the repository.
    /// The next start is a fresh one.
    pub async fn stop(&self) {
        *self.state.lock().await = State::default();
    }

    /// Starts the server if it is neither running nor starting, and waits for it up to
    /// `within`: what a question does first, for a caller that wants it up before asking.
    /// `Found` once it runs; `NotReady` while it still starts.
    pub async fn start(&self, within: Duration) -> Answer<()> {
        match self.server(within).await {
            Ok(_) => Answer::Found(()),
            Err(answer) => answer,
        }
    }

    /// The running server, starting it (or again, after a crash or a new checkout) as needed.
    /// The start runs in the background; this waits for it only up to `within`.
    async fn server(&self, within: Duration) -> Result<Arc<Running>, Answer<()>> {
        let mut done = {
            let mut state = self.state.lock().await;
            if let Some(why) = &state.off {
                return Err(Answer::Unavailable(why.clone()));
            }
            let head = (self.head)(self.root.clone()).await;
            if let Some(running) = &state.running {
                let gone = running.gone.load(std::sync::atomic::Ordering::SeqCst);
                if !gone && running.head == head {
                    return Ok(Arc::clone(running));
                }
                if gone {
                    // 1 s, 2 s, 4 s between tries.
                    let wait = Duration::from_secs(1 << state.restarts.min(2));
                    let why = format!("the {} language server kept stopping", self.adapter.id());
                    return Err(state.stopped(why, wait));
                }
                // A checkout or branch switch: answers for the old tree must not be given.
                state.running = None;
            }
            if let Some(starting) = &state.starting {
                starting.done.clone()
            } else if state.retry_at.is_some_and(|at| Instant::now() < at) {
                return Err(Answer::NotReady);
            } else if self.adapter.find(&self.root).is_empty() {
                // Not kept as a reason to be off: one installed later starts on the next question.
                return Err(Answer::Unavailable(none_installed(&self.adapter)));
            } else {
                self.begin(&mut state, head)
            }
        };
        // Closed when the start ends; past `within`, the question is answered without it.
        let _ = tokio::time::timeout(within, done.changed()).await;
        let state = self.state.lock().await;
        match (&state.running, &state.off) {
            (Some(running), _) => Ok(Arc::clone(running)),
            (None, Some(why)) => Err(Answer::Unavailable(why.clone())),
            (None, None) => Err(Answer::NotReady),
        }
    }

    /// Starts the server on `commit` in the background, leaving it (or why it did not start) in
    /// the state; returns what closes when it ends.
    fn begin(&self, state: &mut State, commit: String) -> tokio::sync::watch::Receiver<()> {
        static STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = STARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (end, done) = tokio::sync::watch::channel(());
        let (adapter, root, connect) = (
            self.adapter.clone(),
            self.root.clone(),
            Arc::clone(&self.connect),
        );
        let shared = Arc::clone(&self.state);
        let task = tokio::spawn(async move {
            let started =
                tokio::time::timeout(START_DEADLINE, launch(&adapter, &root, &connect, commit))
                    .await;
            let mut state = shared.lock().await;
            // Turned off since: this start is no longer the server's.
            if !matches!(&state.starting, Some(s) if s.id == id) {
                return;
            }
            match started {
                Ok(Ok(running)) => state.running = Some(Arc::new(running)),
                Ok(Err(why)) => state.off = Some(why),
                Err(_) => {
                    let why = format!(
                        "the {} language server took too long to start",
                        adapter.id()
                    );
                    let _ = state.stopped(why, Duration::from_secs(5));
                }
            }
            state.starting = None;
            drop(end);
        });
        state.starting = Some(Starting {
            id,
            done: done.clone(),
            _task: AbortOnDrop(task.abort_handle()),
        });
        done
    }

    /// The errors the server finds in `rels`, files of the checkout it serves: each is opened
    /// (or told its text changed) and its errors waited for, for at most `within` in all. A file
    /// it says nothing on in time is `unanswered`, never taken as clean.
    ///
    /// # Errors
    /// `NotReady` while it loads the project; `Unavailable` when there is no server.
    pub async fn diagnostics(&self, rels: &[String], within: Duration) -> Answer<Problems> {
        let server = match self.server(DEADLINE).await {
            Ok(server) => server,
            Err(Answer::Unavailable(why)) => return Answer::Unavailable(why),
            Err(_) => return Answer::NotReady,
        };
        if server.loading().0 {
            return Answer::NotReady;
        }
        let asked = std::time::Instant::now();
        // A server that answers for a file when asked: asked, one file at a time.
        if server.capabilities.diagnostic_provider.is_some() {
            return Answer::Found(self.pulled(&server, rels, asked + within).await);
        }
        let mut waiting = Vec::new();
        for rel in rels.iter().filter(|r| self.serves(r)) {
            let before = self.version_of(&server, rel);
            let Some((uri, _)) = self.sync(&server, rel) else {
                continue;
            };
            // Unchanged and open already: its last errors are its own.
            let fresh = before.is_some() && before == self.version_of(&server, rel);
            waiting.push((rel.clone(), uri, fresh));
        }
        let deadline = asked + within;
        loop {
            let done = {
                let heard = lock(&server.heard);
                let has = |(_, uri, fresh): &(String, lsp::Url, bool)| {
                    heard
                        .diagnostics
                        .get(uri)
                        .is_some_and(|(_, at, _)| *fresh || *at >= asked)
                };
                (waiting.iter().all(has) || std::time::Instant::now() >= deadline)
                    .then(|| problems(&heard, &waiting, asked))
            };
            if let Some(found) = done {
                return Answer::Found(found);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The errors in `rels` asked of a server one file at a time (`textDocument/diagnostic`),
    /// until `deadline`; the files not reached by then are unanswered.
    async fn pulled(
        &self,
        server: &Running,
        rels: &[String],
        deadline: std::time::Instant,
    ) -> Problems {
        let mut out = Problems::default();
        for rel in rels.iter().filter(|r| self.serves(r)) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let Some((uri, _)) = self.sync(server, rel).filter(|_| !left.is_zero()) else {
                out.unanswered.push(rel.clone());
                continue;
            };
            let params = serde_json::json!({"textDocument": {"uri": uri}});
            match server.ask::<PullDiagnostics>(params, left).await {
                Ok(lsp::DocumentDiagnosticReportResult::Report(
                    lsp::DocumentDiagnosticReport::Full(full),
                )) => {
                    out.errors
                        .extend(errors_of(rel, &full.full_document_diagnostic_report.items));
                }
                Ok(_) => out.unanswered.push(rel.clone()),
                Err(why) => {
                    out.failed.get_or_insert(why);
                    out.unanswered.push(rel.clone());
                }
            }
        }
        out
    }

    /// The version of `rel` the server has open, if it has it.
    fn version_of(&self, server: &Running, rel: &str) -> Option<i32> {
        let uri = uri_of(&self.root.join(rel))?;
        lock(&server.open).0.get(&uri).map(|(v, _)| *v)
    }

    /// Opens `rel` in the server, or tells it the text changed; returns the text it has.
    fn sync(&self, server: &Running, rel: &str) -> Option<(lsp::Url, String)> {
        let path = self.root.join(rel);
        let text = std::fs::read_to_string(&path).ok()?;
        let uri = uri_of(&path)?;
        let hash = {
            let mut h = DefaultHasher::new();
            text.hash(&mut h);
            h.finish()
        };
        let mut open = lock(&server.open);
        let (files, order) = &mut *open;
        match files.get(&uri).copied() {
            Some((_, seen)) if seen == hash => {}
            Some((version, _)) => {
                files.insert(uri.clone(), (version + 1, hash));
                server
                    .socket
                    .notify::<note::DidChangeTextDocument>(lsp::DidChangeTextDocumentParams {
                        text_document: lsp::VersionedTextDocumentIdentifier {
                            uri: uri.clone(),
                            version: version + 1,
                        },
                        content_changes: vec![lsp::TextDocumentContentChangeEvent {
                            range: None,
                            range_length: None,
                            text: text.clone(),
                        }],
                    })
                    .ok()?;
            }
            None => {
                let language_id = self.adapter.language_of(rel)?.to_owned();
                server
                    .socket
                    .notify::<note::DidOpenTextDocument>(lsp::DidOpenTextDocumentParams {
                        text_document: lsp::TextDocumentItem {
                            uri: uri.clone(),
                            language_id,
                            version: 1,
                            text: text.clone(),
                        },
                    })
                    .ok()?;
                files.insert(uri.clone(), (1, hash));
                order.push_back(uri.clone());
                while order.len() > OPEN_FILES {
                    let Some(oldest) = order.pop_front() else {
                        break;
                    };
                    files.remove(&oldest);
                    let _ = server.socket.notify::<note::DidCloseTextDocument>(
                        lsp::DidCloseTextDocumentParams {
                            text_document: lsp::TextDocumentIdentifier { uri: oldest },
                        },
                    );
                }
            }
        }
        Some((uri, text))
    }

    /// The server and the position of `rel`:`line`:`col` in its terms, for a question it can take.
    async fn at(
        &self,
        rel: &str,
        line: u32,
        col: u32,
        can: fn(&lsp::ServerCapabilities) -> bool,
    ) -> Result<(Arc<Running>, lsp::TextDocumentPositionParams), Answer<()>> {
        if !self.serves(rel) {
            return Err(Answer::Unavailable(format!(
                "{} serves no {rel}",
                self.adapter.id()
            )));
        }
        let server = self.server(DEADLINE).await?;
        if !can(&server.capabilities) {
            return Err(Answer::Unavailable(format!(
                "the {} language server cannot answer that",
                self.adapter.id()
            )));
        }
        let Some((uri, text)) = self.sync(&server, rel) else {
            return Err(Answer::Unavailable(format!("{rel} could not be read")));
        };
        let row = line.saturating_sub(1);
        let source_line = text.lines().nth(row as usize).unwrap_or_default();
        let position = lsp::Position {
            line: row,
            character: server.encoding.utf16_to_here(source_line, col),
        };
        Ok((
            server,
            lsp::TextDocumentPositionParams {
                text_document: lsp::TextDocumentIdentifier { uri },
                position,
            },
        ))
    }

    /// Places in nit's terms. Outside the checkout, a place is kept only when `outside` asks
    /// (definitions: a dependency is still the answer), with its absolute path and package.
    fn places(
        &self,
        server: &Running,
        found: Vec<(lsp::Url, lsp::Position)>,
        outside: bool,
    ) -> Vec<Place> {
        let mut lines: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let mut out = Vec::new();
        for (uri, pos) in found {
            let Some(path) = path_of(&uri) else { continue };
            let (rel, there) = match relative(&self.root, &path) {
                Some(rel) => (rel, None),
                None if outside => match path.to_str() {
                    Some(abs) => (abs.to_owned(), Some(crate::outside::package_of(&path))),
                    None => continue,
                },
                None => continue,
            };
            let text = lines.entry(path.clone()).or_insert_with(|| {
                std::fs::read_to_string(&path)
                    .map_or_default(|t| t.lines().map(str::to_owned).collect())
            });
            let line = text.get(pos.line as usize).map_or("", String::as_str);
            let place = Place {
                path: rel,
                line: pos.line + 1,
                col: server.encoding.here_to_utf16(line, pos.character),
                outside: there,
            };
            if !out.contains(&place) {
                out.push(place);
            }
        }
        out
    }

    /// An empty answer from a server that was loading its project when asked, or still is,
    /// means "not yet", not "none".
    fn answer(server: &Running, asked: (bool, u64), found: Vec<Place>) -> Answer<Vec<Place>> {
        let none = found.is_empty();
        Self::unless_loading(server, asked, found, none)
    }

    /// Nothing found while the server was loading (when asked, when it answered, or in between)
    /// is not an answer: the project may not be read yet.
    fn unless_loading<T>(server: &Running, asked: (bool, u64), found: T, none: bool) -> Answer<T> {
        let now = server.loading();
        if none && (asked.0 || now.0 || now.1 != asked.1) {
            return Answer::NotReady;
        }
        Answer::Found(found)
    }
}

fn none_installed(server: &Server) -> String {
    format!("no {} language server is installed", server.id())
}

/// Starts the server for `root` and shakes hands with it.
async fn launch(
    adapter: &Server,
    root: &Path,
    connect: &Connect,
    commit: String,
) -> Result<Running, String> {
    let (asked, at) = (adapter.clone(), root.to_owned());
    if let Some(why) = tokio::task::spawn_blocking(move || asked.declines(&at))
        .await
        .map_err(|e| e.to_string())?
    {
        return Err(why.to_owned());
    }
    let commands = adapter.find(root);
    let Some(command) = commands.first() else {
        return Err(none_installed(adapter));
    };
    let connection = (connect)(command, root)
        .map_err(|e| format!("{} did not start: {e}", command.program.display()))?;
    let heard = Arc::new(Mutex::new(Heard::default()));
    let folder = lsp::WorkspaceFolder {
        uri: uri_of(root).ok_or("the checkout has no file URI")?,
        name: "nit".into(),
    };
    let (main, socket) = MainLoop::new_client(|_server| {
        let mut router = Router::new(Arc::clone(&heard));
        router
            // The server's own requests, each answered or it stalls.
            .request::<req::WorkspaceConfiguration, _>(|_, params| {
                std::future::ready(Ok(vec![Value::Null; params.items.len()]))
            })
            .request::<req::RegisterCapability, _>(|_, _| std::future::ready(Ok(())))
            .request::<req::UnregisterCapability, _>(|_, _| std::future::ready(Ok(())))
            .request::<req::WorkDoneProgressCreate, _>(|_, _| std::future::ready(Ok(())))
            .request::<req::WorkspaceFoldersRequest, _>({
                let folder = folder.clone();
                move |_, ()| std::future::ready(Ok(Some(vec![folder.clone()])))
            })
            // Read here, not with `notification`: params that don't parse (a progress that
            // isn't work done) would end the main loop.
            .unhandled_notification(|heard, n| {
                if n.method == <note::Progress as note::Notification>::METHOD {
                    if let Ok(p) = serde_json::from_value::<lsp::ProgressParams>(n.params) {
                        progress(heard, p);
                    }
                } else if n.method == <note::PublishDiagnostics as note::Notification>::METHOD {
                    if let Ok(p) = serde_json::from_value::<lsp::PublishDiagnosticsParams>(n.params)
                    {
                        lock(heard)
                            .diagnostics
                            .insert(p.uri, (p.version, std::time::Instant::now(), p.diagnostics));
                    }
                }
                ControlFlow::Continue(())
            });
        router
    });
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended = Arc::clone(&gone);
    let (reader, writer) = (connection.reader, connection.writer);
    // async-lsp's main loop panics when its last socket goes while it runs, so it keeps one
    // of its own; it ends when the server's pipes close, or when nit lets go of the server.
    let own = socket.clone();
    let main_loop = tokio::spawn(async move {
        // The server stopped, or its pipes did: the next question starts another.
        let _ = main
            .run_buffered(reader.compat(), writer.compat_write())
            .await;
        ended.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(own);
    });
    let running = Running {
        socket,
        heard,
        capabilities: lsp::ServerCapabilities::default(),
        encoding: Encoding::Utf16,
        next_id: Mutex::new(0),
        open: Mutex::new((HashMap::new(), VecDeque::new())),
        head: commit,
        gone,
        _main_loop: AbortOnDrop(main_loop.abort_handle()),
        _guard: connection.guard,
    };
    let result = running
        .ask::<req::Initialize>(initialize_params(root, folder, adapter), START_DEADLINE)
        .await
        .map_err(|e| format!("the {} language server did not start: {e}", adapter.id()))?;
    running
        .socket
        .notify::<note::Initialized>(lsp::InitializedParams {})
        .map_err(|e| e.to_string())?;
    Ok(Running {
        capabilities: result.capabilities.clone(),
        encoding: Encoding::of(result.capabilities.position_encoding.as_ref()),
        ..running
    })
}

impl Running {
    /// Whether it is loading now, and a mark to compare a later moment with.
    fn loading(&self) -> (bool, u64) {
        let heard = lock(&self.heard);
        (!heard.working.is_empty(), heard.begun)
    }

    /// Asks the server, with a deadline. A question past its deadline, or dropped because the page
    /// moved on, is cancelled in the server too.
    async fn ask<R: req::Request>(
        &self,
        params: R::Params,
        deadline: Duration,
    ) -> Result<R::Result, String>
    where
        R::Result: Send + 'static,
    {
        let (id, mut pending) = {
            // Ids are given in the order requests reach the main loop, which is the order they
            // start: start them one at a time, counting, and the count is the id.
            let mut next = lock(&self.next_id);
            let id = *next;
            *next += 1;
            let mut pending = Box::pin(self.socket.request::<R>(params));
            let mut cx = Context::from_waker(Waker::noop());
            if let Poll::Ready(result) = pending.as_mut().poll(&mut cx) {
                return result.map_err(|e| e.to_string());
            }
            (id, pending)
        };
        let mut cancel = Cancel {
            socket: self.socket.clone(),
            id: Some(id),
        };
        let result = tokio::time::timeout(deadline, &mut pending).await;
        match result {
            Ok(answer) => {
                cancel.id = None;
                answer.map_err(|e| e.to_string())
            }
            Err(_) => Err(format!("{NO_ANSWER} {} ms", deadline.as_millis())),
        }
    }
}

/// A progress the server reports: a begun one is loading until it ends.
/// The errors heard for the files waited on; a file with none heard since it was asked about
/// (or, unchanged and open already, ever) is unanswered.
fn problems(
    heard: &Heard,
    waiting: &[(String, lsp::Url, bool)],
    asked: std::time::Instant,
) -> Problems {
    let mut out = Problems::default();
    for (rel, uri, fresh) in waiting {
        let Some((_, _, found)) = heard
            .diagnostics
            .get(uri)
            .filter(|(_, at, _)| *fresh || *at >= asked)
        else {
            out.unanswered.push(rel.clone());
            continue;
        };
        out.errors.extend(errors_of(rel, found));
    }
    out
}

/// `textDocument/diagnostic` with only the document: lsp-types sends its unset fields as null,
/// which TypeScript 7's server refuses.
enum PullDiagnostics {}

impl req::Request for PullDiagnostics {
    type Params = Value;
    type Result = lsp::DocumentDiagnosticReportResult;
    const METHOD: &'static str = "textDocument/diagnostic";
}

/// The errors among a file's diagnostics, as nit keeps them.
fn errors_of(rel: &str, found: &[lsp::Diagnostic]) -> Vec<Problem> {
    found
        .iter()
        .filter(|d| d.severity == Some(lsp::DiagnosticSeverity::ERROR))
        .map(|d| Problem {
            path: rel.to_owned(),
            line: d.range.start.line + 1,
            message: d.message.clone(),
            code: d.code.as_ref().map(|c| match c {
                lsp::NumberOrString::Number(n) => n.to_string(),
                lsp::NumberOrString::String(s) => s.clone(),
            }),
        })
        .collect()
}

fn progress(heard: &Mutex<Heard>, p: lsp::ProgressParams) {
    let token = match p.token {
        lsp::NumberOrString::Number(n) => n.to_string(),
        lsp::NumberOrString::String(s) => s,
    };
    let lsp::ProgressParamsValue::WorkDone(work) = p.value;
    let mut now = lock(heard);
    match work {
        lsp::WorkDoneProgress::Begin(_) => {
            now.working.insert(token);
            now.begun += 1;
        }
        lsp::WorkDoneProgress::End(_) => {
            now.working.remove(&token);
        }
        lsp::WorkDoneProgress::Report(_) => {}
    }
}

/// Cancels request `id` in the server unless it was answered: on a deadline, or when the
/// question is dropped.
struct Cancel {
    socket: ServerSocket,
    id: Option<i32>,
}

impl Drop for Cancel {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let _ = self.socket.notify::<note::Cancel>(lsp::CancelParams {
                id: lsp::NumberOrString::Number(id),
            });
        }
    }
}

fn initialize_params(
    root: &Path,
    folder: lsp::WorkspaceFolder,
    adapter: &Server,
) -> lsp::InitializeParams {
    #[allow(deprecated, reason = "root_uri is still what some servers read")]
    lsp::InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: uri_of(root),
        workspace_folders: Some(vec![folder]),
        initialization_options: Some(adapter.initialization_options(root)),
        client_info: Some(lsp::ClientInfo {
            name: "nit".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }),
        capabilities: lsp::ClientCapabilities {
            general: Some(lsp::GeneralClientCapabilities {
                position_encodings: Some(vec![
                    lsp::PositionEncodingKind::UTF16,
                    lsp::PositionEncodingKind::UTF8,
                ]),
                ..Default::default()
            }),
            window: Some(lsp::WindowClientCapabilities {
                work_done_progress: Some(true),
                ..Default::default()
            }),
            workspace: Some(lsp::WorkspaceClientCapabilities {
                configuration: Some(true),
                workspace_folders: Some(true),
                // The server watches the files itself: nit does not, so it says it can't.
                did_change_watched_files: Some(lsp::DidChangeWatchedFilesClientCapabilities {
                    dynamic_registration: Some(false),
                    relative_pattern_support: None,
                }),
                ..Default::default()
            }),
            text_document: Some(lsp::TextDocumentClientCapabilities {
                definition: Some(lsp::GotoCapability {
                    dynamic_registration: None,
                    link_support: Some(true),
                }),
                references: Some(lsp::DynamicRegistrationClientCapabilities {
                    dynamic_registration: None,
                }),
                document_symbol: Some(lsp::DocumentSymbolClientCapabilities {
                    hierarchical_document_symbol_support: Some(true),
                    ..Default::default()
                }),
                hover: Some(lsp::HoverClientCapabilities {
                    dynamic_registration: None,
                    content_format: Some(vec![lsp::MarkupKind::Markdown]),
                }),
                type_definition: Some(lsp::GotoCapability {
                    dynamic_registration: None,
                    link_support: Some(true),
                }),
                implementation: Some(lsp::GotoCapability {
                    dynamic_registration: None,
                    link_support: Some(true),
                }),
                call_hierarchy: Some(lsp::CallHierarchyClientCapabilities {
                    dynamic_registration: None,
                }),
                // Errors, pushed (most servers) or pulled (TypeScript 7's own, 3.17's way).
                publish_diagnostics: Some(lsp::PublishDiagnosticsClientCapabilities {
                    version_support: Some(true),
                    ..Default::default()
                }),
                diagnostic: Some(lsp::DiagnosticClientCapabilities {
                    dynamic_registration: None,
                    related_document_support: Some(false),
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Reads the commit checked out at a root, to notice a checkout or branch switch. It is asked
/// before every question, so whoever has a cheaper way than starting git gives it
/// ([`Lsp::reading_head`]).
pub type ReadHead =
    Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = String> + Send>> + Send + Sync>;

/// The commit checked out, as git itself says: about 10 ms to start it.
async fn head(root: PathBuf) -> String {
    tokio::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .map_or_default(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// A file URI for a real path. One normal form both ways: symlinks resolved.
fn uri_of(path: &Path) -> Option<lsp::Url> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    lsp::Url::from_file_path(real).ok()
}

fn path_of(uri: &lsp::Url) -> Option<PathBuf> {
    let path = uri.to_file_path().ok()?;
    Some(std::fs::canonicalize(&path).unwrap_or(path))
}

/// `path` relative to `root`, both real paths. A server that lowercased the path (some do, on a
/// case-insensitive disk) is matched without case, and the file's own spelling is kept.
fn relative(root: &Path, path: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(root) {
        return rel.to_str().map(str::to_owned);
    }
    let (r, p) = (root.to_str()?.to_lowercase(), path.to_str()?);
    let rest = p
        .to_lowercase()
        .strip_prefix(&r)?
        .trim_start_matches('/')
        .to_owned();
    let real = std::fs::canonicalize(root.join(&rest)).ok()?;
    real.strip_prefix(root)
        .ok()?
        .to_str()
        .map(str::to_owned)
        .or(Some(rest))
}

/// A hover's contents as one Markdown text: code in fences, in the order the server gave them.
fn hover_markdown(contents: lsp::HoverContents) -> String {
    let marked = |m: lsp::MarkedString| match m {
        lsp::MarkedString::String(text) => text,
        lsp::MarkedString::LanguageString(code) => {
            format!("```{}\n{}\n```", code.language, code.value)
        }
    };
    match contents {
        lsp::HoverContents::Markup(m) => m.value,
        lsp::HoverContents::Scalar(m) => marked(m),
        lsp::HoverContents::Array(all) => {
            all.into_iter().map(marked).collect::<Vec<_>>().join("\n\n")
        }
    }
}

/// How [`Running::ask`] says a question ran past its deadline.
const NO_ANSWER: &str = "no answer within";

/// A question that failed. A server busy with a change in the project (LSP's `ContentModified`,
/// -32801, which rust-analyzer sends while it indexes; `ServerCancelled`, -32802), or one that
/// didn't answer in time, means "ask again soon", not "can't": the same as still loading.
fn failed<T>(why: String) -> Answer<T> {
    if why.contains("jsonrpc error -32801")
        || why.contains("jsonrpc error -32802")
        || why.starts_with(NO_ANSWER)
    {
        Answer::NotReady
    } else {
        Answer::Unavailable(why)
    }
}

fn definition_targets(
    answer: Option<lsp::GotoDefinitionResponse>,
) -> Vec<(lsp::Url, lsp::Position)> {
    match answer {
        None => Vec::new(),
        Some(lsp::GotoDefinitionResponse::Scalar(l)) => vec![(l.uri, l.range.start)],
        Some(lsp::GotoDefinitionResponse::Array(ls)) => {
            ls.into_iter().map(|l| (l.uri, l.range.start)).collect()
        }
        // A link's selection range is the name itself; its target range is the whole declaration.
        Some(lsp::GotoDefinitionResponse::Link(ls)) => ls
            .into_iter()
            .map(|l| (l.target_uri, l.target_selection_range.start))
            .collect(),
    }
}

fn symbol_kind(kind: lsp::SymbolKind) -> &'static str {
    match kind {
        lsp::SymbolKind::CLASS => "class",
        lsp::SymbolKind::METHOD | lsp::SymbolKind::CONSTRUCTOR => "method",
        lsp::SymbolKind::FUNCTION => "function",
        lsp::SymbolKind::INTERFACE => "interface",
        lsp::SymbolKind::ENUM => "enum",
        lsp::SymbolKind::MODULE | lsp::SymbolKind::NAMESPACE => "module",
        lsp::SymbolKind::CONSTANT => "constant",
        lsp::SymbolKind::PROPERTY | lsp::SymbolKind::FIELD => "property",
        lsp::SymbolKind::TYPE_PARAMETER | lsp::SymbolKind::STRUCT => "type",
        _ => "variable",
    }
}

#[async_trait]
impl CodeIntel for Lsp {
    fn source(&self) -> Source {
        Source::Lsp
    }

    async fn probe(&self) -> IntelProbe {
        let commands = self.adapter.find(&self.root);
        let Some(command) = commands.first() else {
            return IntelProbe {
                installed: false,
                version: None,
                note: Some(none_installed(&self.adapter)),
            };
        };
        let version = if self.adapter.says_version() {
            version_of(command, &self.root).await
        } else {
            None
        };
        IntelProbe {
            installed: true,
            version,
            note: Some(command.program.display().to_string()),
        }
    }

    async fn definition(&self, path: &str, line: u32, col: u32) -> Answer<Vec<Place>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.definition_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::GotoDefinitionParams {
            text_document_position_params: at,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
            partial_result_params: lsp::PartialResultParams::default(),
        };
        let loading = server.loading();
        match server.ask::<req::GotoDefinition>(params, DEADLINE).await {
            Ok(found) => Self::answer(
                &server,
                loading,
                self.places(&server, definition_targets(found), true),
            ),
            Err(why) => failed(why),
        }
    }

    async fn type_definition(&self, path: &str, line: u32, col: u32) -> Answer<Vec<Place>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.type_definition_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::request::GotoTypeDefinitionParams {
            text_document_position_params: at,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
            partial_result_params: lsp::PartialResultParams::default(),
        };
        let loading = server.loading();
        match server
            .ask::<req::GotoTypeDefinition>(params, DEADLINE)
            .await
        {
            Ok(found) => Self::answer(
                &server,
                loading,
                self.places(&server, definition_targets(found), true),
            ),
            Err(why) => failed(why),
        }
    }

    async fn implementations(&self, path: &str, line: u32, col: u32) -> Answer<Vec<Place>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.implementation_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::request::GotoImplementationParams {
            text_document_position_params: at,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
            partial_result_params: lsp::PartialResultParams::default(),
        };
        let loading = server.loading();
        match server
            .ask::<req::GotoImplementation>(params, DEADLINE)
            .await
        {
            Ok(found) => Self::answer(
                &server,
                loading,
                self.places(&server, definition_targets(found), false),
            ),
            Err(why) => failed(why),
        }
    }

    async fn incoming_calls(&self, path: &str, line: u32, col: u32) -> Answer<Vec<Place>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.call_hierarchy_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let loading = server.loading();
        let prepare = lsp::CallHierarchyPrepareParams {
            text_document_position_params: at,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
        };
        let items = match server
            .ask::<req::CallHierarchyPrepare>(prepare, DEADLINE)
            .await
        {
            Ok(items) => items.unwrap_or_default(),
            Err(why) => return failed(why),
        };
        let mut found = Vec::new();
        for item in items {
            let params = lsp::CallHierarchyIncomingCallsParams {
                item,
                work_done_progress_params: lsp::WorkDoneProgressParams::default(),
                partial_result_params: lsp::PartialResultParams::default(),
            };
            match server
                .ask::<req::CallHierarchyIncomingCalls>(params, DEADLINE)
                .await
            {
                Ok(calls) => {
                    for call in calls.unwrap_or_default() {
                        for range in call.from_ranges {
                            found.push((call.from.uri.clone(), range.start));
                        }
                    }
                }
                Err(why) => return failed(why),
            }
        }
        Self::answer(&server, loading, self.places(&server, found, false))
    }

    async fn references(&self, path: &str, line: u32, col: u32) -> Answer<Vec<Place>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.references_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::ReferenceParams {
            text_document_position: at,
            context: lsp::ReferenceContext {
                include_declaration: true,
            },
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
            partial_result_params: lsp::PartialResultParams::default(),
        };
        let loading = server.loading();
        match server.ask::<req::References>(params, DEADLINE).await {
            Ok(found) => {
                let found = found
                    .unwrap_or_default()
                    .into_iter()
                    .map(|l| (l.uri, l.range.start))
                    .collect();
                Self::answer(&server, loading, self.places(&server, found, false))
            }
            Err(why) => failed(why),
        }
    }

    async fn hover(&self, path: &str, line: u32, col: u32) -> Answer<Option<String>> {
        let (server, at) = match self
            .at(path, line, col, |c| c.hover_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::HoverParams {
            text_document_position_params: at,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
        };
        let loading = server.loading();
        match server.ask::<req::HoverRequest>(params, DEADLINE).await {
            Ok(found) => {
                let text = found
                    .map(|h| hover_markdown(h.contents))
                    .filter(|t| !t.trim().is_empty());
                let none = text.is_none();
                Self::unless_loading(&server, loading, text, none)
            }
            Err(why) => failed(why),
        }
    }

    async fn document_symbols(&self, path: &str) -> Answer<Vec<OutlineSymbol>> {
        let (server, at) = match self
            .at(path, 1, 0, |c| c.document_symbol_provider.is_some())
            .await
        {
            Ok(found) => found,
            Err(answer) => return retype(answer),
        };
        let params = lsp::DocumentSymbolParams {
            text_document: at.text_document,
            work_done_progress_params: lsp::WorkDoneProgressParams::default(),
            partial_result_params: lsp::PartialResultParams::default(),
        };
        let text: Vec<String> = std::fs::read_to_string(self.root.join(path))
            .map_or_default(|t| t.lines().map(str::to_owned).collect());
        let col = |p: lsp::Position| {
            server.encoding.here_to_utf16(
                text.get(p.line as usize).map_or("", String::as_str),
                p.character,
            )
        };
        match server
            .ask::<req::DocumentSymbolRequest>(params, DEADLINE)
            .await
        {
            Ok(Some(lsp::DocumentSymbolResponse::Nested(symbols))) => {
                let mut out = Vec::new();
                let mut stack: Vec<lsp::DocumentSymbol> = symbols.into_iter().rev().collect();
                while let Some(s) = stack.pop() {
                    out.push(OutlineSymbol {
                        name: s.name.clone(),
                        kind: symbol_kind(s.kind).into(),
                        line: s.range.start.line + 1,
                        end_line: s.range.end.line + 1,
                        name_line: s.selection_range.start.line + 1,
                        name_col: col(s.selection_range.start),
                    });
                    stack.extend(s.children.unwrap_or_default().into_iter().rev());
                }
                Answer::Found(out)
            }
            Ok(Some(lsp::DocumentSymbolResponse::Flat(symbols))) => Answer::Found(
                symbols
                    .into_iter()
                    .map(|s| OutlineSymbol {
                        name: s.name,
                        kind: symbol_kind(s.kind).into(),
                        line: s.location.range.start.line + 1,
                        end_line: s.location.range.end.line + 1,
                        name_line: s.location.range.start.line + 1,
                        name_col: col(s.location.range.start),
                    })
                    .collect(),
            ),
            Ok(None) => Answer::Found(Vec::new()),
            Err(why) => failed(why),
        }
    }
}

fn retype<T>(answer: Answer<()>) -> Answer<T> {
    match answer {
        Answer::Found(()) | Answer::NotReady => Answer::NotReady,
        Answer::Unavailable(why) => Answer::Unavailable(why),
    }
}

impl Drop for Lsp {
    fn drop(&mut self) {
        // Best effort: say goodbye, then the connection's guard kills the process group.
        if let Ok(state) = self.state.try_lock() {
            if let Some(running) = &state.running {
                let _ = running.socket.notify::<note::Exit>(());
            }
        }
    }
}

/// What a server program says its version is (`--version`), or `None`.
/// A program that hangs is killed after [`VERSION_DEADLINE`].
async fn version_of(command: &Command, root: &Path) -> Option<String> {
    let asked = tokio::process::Command::new(&command.program)
        .arg(command.version_arg)
        .envs(command.env.iter().map(|(k, v)| (k, v)))
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(VERSION_DEADLINE, asked)
        .await
        .ok()?
        .ok()
        .map(|o| {
            // The first line, without the program's own name: "rust-analyzer 1.91.0 (…)" is
            // 1.91.0, "golang.org/x/tools/gopls v0.23.0" is v0.23.0.
            version_in(
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .filter(|v| !v.is_empty())
}

/// The version in a program's `--version` line: its first word that starts with a digit, or a
/// `v` and a digit.
fn version_in(line: &str) -> String {
    line.split_whitespace()
        .find(|w| {
            let w = w.strip_prefix('v').unwrap_or(w);
            w.starts_with(|c: char| c.is_ascii_digit())
        })
        .unwrap_or(line.trim())
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_from_each_servers_own_wording() {
        assert_eq!(version_in("Version 7.0.2"), "7.0.2");
        assert_eq!(version_in("golang.org/x/tools/gopls v0.23.0"), "v0.23.0");
        assert_eq!(
            version_in("Apple clangd version 21.0.0 (clang-2100.1.1.101)"),
            "21.0.0"
        );
        assert_eq!(
            version_in("rust-analyzer 1.91.0 (f8297e3 2025-10-28)"),
            "1.91.0"
        );
        assert_eq!(version_in("pyright 1.1.400"), "1.1.400");
    }

    #[test]
    fn a_start_that_keeps_timing_out_counts_toward_leaving_the_server_off() {
        let mut state = State::default();
        for _ in 0..RESTARTS {
            assert_eq!(
                state.stopped("slow".into(), Duration::from_secs(5)),
                Answer::NotReady
            );
            assert!(state.retry_at.is_some() && state.off.is_none());
        }
        assert_eq!(
            state.stopped("slow".into(), Duration::from_secs(5)),
            Answer::Unavailable("slow".into())
        );
        assert_eq!(state.off.as_deref(), Some("slow"));
    }

    #[tokio::test]
    async fn a_server_that_logs_bytes_that_are_not_text_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let alive = dir.path().join("alive");
        let script = format!(
            "printf '\\377\\n' >&2; sleep 1; echo still here >&2; touch {}; cat > /dev/null",
            alive.display()
        );
        let logging = Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
            version_arg: "--version",
            env: Vec::new(),
        };
        let server = spawn()(&logging, dir.path()).unwrap();
        for _ in 0..100 {
            if alive.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        drop(server);
        assert!(alive.exists(), "the server lived past its log");
    }

    #[tokio::test]
    async fn a_program_that_hangs_on_its_version_is_given_up_on() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("server");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hang = Command {
            program,
            args: vec![],
            version_arg: "--version",
            env: Vec::new(),
        };
        let version =
            tokio::time::timeout(VERSION_DEADLINE * 2, version_of(&hang, dir.path())).await;
        assert_eq!(version, Ok(None));
    }

    #[test]
    fn columns_convert_between_utf16_and_the_servers_encoding() {
        let line = "const café = \"é—€\"; export const total = toCents(12.5);";
        // `toCents` starts at UTF-16 column 41.
        assert_eq!(Encoding::Utf8.utf16_to_here(line, 41), 47);
        assert_eq!(Encoding::Utf8.here_to_utf16(line, 47), 41);
        assert_eq!(Encoding::Utf16.utf16_to_here(line, 41), 41);
        assert_eq!(Encoding::Utf32.utf16_to_here(line, 41), 41);
        // An emoji is two UTF-16 units, one UTF-32 character and four UTF-8 bytes.
        let emoji = "let 🦀 = x;";
        assert_eq!(Encoding::Utf32.utf16_to_here(emoji, 7), 6);
        assert_eq!(Encoding::Utf8.utf16_to_here(emoji, 7), 9);
        assert_eq!(Encoding::Utf32.here_to_utf16(emoji, 6), 7);
    }

    #[test]
    fn definitions_come_as_locations_or_links() {
        let uri = lsp::Url::parse("file:///r/a.ts").unwrap();
        let at = |line, character| lsp::Position { line, character };
        let range = |l| lsp::Range {
            start: at(l, 2),
            end: at(l, 5),
        };
        let location = lsp::Location {
            uri: uri.clone(),
            range: range(1),
        };
        assert_eq!(
            definition_targets(Some(lsp::GotoDefinitionResponse::Scalar(location.clone()))),
            [(uri.clone(), at(1, 2))]
        );
        assert_eq!(
            definition_targets(Some(lsp::GotoDefinitionResponse::Array(vec![location]))),
            [(uri.clone(), at(1, 2))]
        );
        let link = lsp::LocationLink {
            origin_selection_range: None,
            target_uri: uri.clone(),
            target_range: lsp::Range {
                start: at(0, 0),
                end: at(9, 1),
            },
            target_selection_range: range(3),
        };
        assert_eq!(
            definition_targets(Some(lsp::GotoDefinitionResponse::Link(vec![link]))),
            [(uri, at(3, 2))],
            "the name, not the whole declaration"
        );
        assert_eq!(definition_targets(None), []);
    }

    #[test]
    fn a_path_the_server_lowercased_is_matched_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("Src")).unwrap();
        std::fs::write(root.join("Src/Money.ts"), "").unwrap();
        assert_eq!(
            relative(&root, &root.join("Src/Money.ts")).as_deref(),
            Some("Src/Money.ts")
        );
        let lowered = PathBuf::from(root.to_str().unwrap().to_lowercase()).join("src/money.ts");
        if lowered.exists() {
            // A case-insensitive disk: the server's spelling is mapped to the file's own.
            assert_eq!(relative(&root, &lowered).as_deref(), Some("Src/Money.ts"));
        }
        assert_eq!(relative(&root, Path::new("/elsewhere/x.ts")), None);
    }
}

#[cfg(test)]
mod failed_tests {
    use super::*;

    #[test]
    fn a_busy_or_slow_server_is_not_ready_and_anything_else_is_unavailable() {
        let busy: Answer<()> = failed("content modified (jsonrpc error -32801)".into());
        assert_eq!(busy, Answer::NotReady);
        let cancelled: Answer<()> = failed("server cancelled (jsonrpc error -32802)".into());
        assert_eq!(cancelled, Answer::NotReady);
        let slow: Answer<()> = failed(format!("{NO_ANSWER} 2000 ms"));
        assert_eq!(slow, Answer::NotReady);
        let broken: Answer<()> = failed("method not found (jsonrpc error -32601)".into());
        assert!(matches!(broken, Answer::Unavailable(_)));
    }
}
