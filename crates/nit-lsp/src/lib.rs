//! A project's language server, asked through [`Lsp`] on `async-lsp`. Its rules come from how other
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
mod encoding;
mod install;
pub mod outside;
mod problems;
mod process;
mod questions;
mod trust;

pub use adapters::{adapters, rust, typescript, Adapter, Candidate, Command};
pub use declared::{Declared, Server};
pub use install::installing;
pub use trust::on_path;

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use async_lsp::router::Router;
use async_lsp::{MainLoop, ServerSocket};
use lsp_types as lsp;
use lsp_types::notification as note;
use lsp_types::request as req;
use serde_json::Value;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::code_intel::{Answer, Unanswered};

use encoding::Encoding;
use problems::{progress, published, Heard};
pub use problems::{Problem, Problems};
use process::version_of;
pub use process::{spawn, stop_all, Connect, Connection};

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

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// The program it runs.
    program: PathBuf,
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
    /// When a question last needed this server.
    last_used: Mutex<Instant>,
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
    fn stopped(&mut self, why: String, wait: Duration) -> Unanswered {
        self.restarts += 1;
        self.running = None;
        if self.restarts > RESTARTS {
            self.off = Some(why.clone());
            return Unanswered::Unavailable(why);
        }
        self.retry_at = Some(Instant::now() + wait);
        Unanswered::NotReady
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
            last_used: Mutex::new(Instant::now()),
        }
    }

    /// Records that a question needed this server just now.
    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    /// How long since a question last needed this server.
    #[must_use]
    pub fn idle_for(&self) -> Duration {
        lock(&self.last_used).elapsed()
    }

    /// Stops a running or starting server that no question has needed for `after`. Returns whether
    /// it stopped one; the next question starts it again.
    pub async fn stop_if_idle(&self, after: Duration) -> bool {
        if self.idle_for() < after {
            return false;
        }
        let mut state = self.state.lock().await;
        if state.running.is_none() && state.starting.is_none() {
            return false;
        }
        *state = State::default();
        true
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
        let program = find(&self.adapter, &self.root).await;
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

    /// Why it waits for the reviewer to turn it on, rather than starting on its own (a language's
    /// default, an agent's question): what it runs beyond reading files, or that its program is
    /// the checkout's own. `None` when nothing of the branch's runs.
    pub async fn held_back(&self) -> Option<String> {
        if let Some(caution) = self.adapter.caution() {
            return Some(caution.to_owned());
        }
        let program = find(&self.adapter, &self.root).await?.program;
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let inside = real(&program)
            .strip_prefix(real(&self.root))
            .ok()?
            .to_path_buf();
        Some(format!("It runs {} from this checkout.", inside.display()))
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

    /// The program running as this server, by its file's name (`tsrs`, `gopls`): none while
    /// none runs. A language may have several servers, so this says more than `id`.
    pub async fn running(&self) -> Option<String> {
        let state = self.state.lock().await;
        let program = &state.running.as_ref()?.program;
        Some(program.file_stem()?.to_string_lossy().into_owned())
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
        let (running, off) = {
            let state = self.state.lock().await;
            (state.running.is_some(), state.off.is_some())
        };
        running || (!off && find(&self.adapter, &self.root).await.is_some())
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
        self.server(within).await.map(|_| ()).into()
    }

    /// The running server, starting it (or again, after a crash or a new checkout) as needed.
    /// The start runs in the background; this waits for it only up to `within`.
    async fn server(&self, within: Duration) -> Result<Arc<Running>, Unanswered> {
        self.touch();
        // Outside the lock: git takes a while to start, and a status waits for no question.
        let head = (self.head)(self.root.clone()).await;
        let next = self.next(&mut *self.state.lock().await, &head)?;
        let mut done = match next {
            Next::Running(running) => return Ok(running),
            Next::Wait(done) => done,
            Next::Start => {
                if find(&self.adapter, &self.root).await.is_none() {
                    // Not kept as a reason to be off: one installed later starts on the next
                    // question.
                    return Err(Unanswered::Unavailable(none_installed(&self.adapter)));
                }
                let mut state = self.state.lock().await;
                // Another question may have started it while the program was looked for.
                match self.next(&mut state, &head)? {
                    Next::Running(running) => return Ok(running),
                    Next::Wait(done) => done,
                    Next::Start => self.begin(&mut state, head),
                }
            }
        };
        // Closed when the start ends; past `within`, the question is answered without it.
        let _ = tokio::time::timeout(within, done.changed()).await;
        let state = self.state.lock().await;
        match (&state.running, &state.off) {
            (Some(running), _) => Ok(Arc::clone(running)),
            (None, Some(why)) => Err(Unanswered::Unavailable(why.clone())),
            (None, None) => Err(Unanswered::NotReady),
        }
    }

    /// What a question on `head` does next, by the state: ask the running server, wait for a
    /// start, or start one.
    fn next(&self, state: &mut State, head: &str) -> Result<Next, Unanswered> {
        if let Some(why) = &state.off {
            return Err(Unanswered::Unavailable(why.clone()));
        }
        if let Some(running) = &state.running {
            let gone = running.gone.load(std::sync::atomic::Ordering::SeqCst);
            if !gone && running.head == head {
                return Ok(Next::Running(Arc::clone(running)));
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
            return Ok(Next::Wait(starting.done.clone()));
        }
        if state.retry_at.is_some_and(|at| Instant::now() < at) {
            return Err(Unanswered::NotReady);
        }
        Ok(Next::Start)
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
}

/// What a question does next ([`Lsp::next`]).
enum Next {
    Running(Arc<Running>),
    /// A start is running: what closes when it ends.
    Wait(tokio::sync::watch::Receiver<()>),
    Start,
}

/// The program that serves `root`. Finding one can start git (`git ls-files`, to tell whether
/// the branch committed it), so it runs off the async threads.
async fn find(adapter: &Server, root: &Path) -> Option<Command> {
    let (adapter, root) = (adapter.clone(), root.to_owned());
    tokio::task::spawn_blocking(move || adapter.find(&root))
        .await
        .ok()
        .flatten()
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
    let found = tokio::task::spawn_blocking(move || match asked.declines(&at) {
        Some(why) => Err(why.to_owned()),
        None => asked.find(&at).ok_or_else(|| none_installed(&asked)),
    });
    let command = found.await.map_err(|e| e.to_string())??;
    let connection = (connect)(&command, root)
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
                        published(heard, p);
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
        program: command.program.clone(),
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
    ) -> Result<R::Result, Unanswered>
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
                return result.map_err(Unanswered::from);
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
                answer.map_err(Unanswered::from)
            }
            Err(_) => Err(Unanswered::NotReady),
        }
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
    tokio::process::Command::from(trust::git(&root))
        .args(["rev-parse", "HEAD"])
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_keeps_timing_out_counts_toward_leaving_the_server_off() {
        let mut state = State::default();
        for _ in 0..RESTARTS {
            assert_eq!(
                state.stopped("slow".into(), Duration::from_secs(5)),
                Unanswered::NotReady
            );
            assert!(state.retry_at.is_some() && state.off.is_none());
        }
        assert_eq!(
            state.stopped("slow".into(), Duration::from_secs(5)),
            Unanswered::Unavailable("slow".into())
        );
        assert_eq!(state.off.as_deref(), Some("slow"));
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
