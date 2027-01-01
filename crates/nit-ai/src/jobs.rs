//! Apply passes and read-only jobs, written once against `nit_agents::AgentSession`, for every
//! agent nit drives. Beside this file: `setup` picks the agent and its sign-in, `confine`
//! answers its permission requests and `auth` reads its sign-in. The page's requests for them
//! are the binary's (`server/agent.rs`).
//!
//! The agent reads and edits files in the checkout and nothing else: every permission request
//! is answered by [`confine`], and snapshots before and after an apply pass give its exact
//! changes and its undo.

mod apply;
pub mod ask;
mod auth;
mod confine;
mod drive;
pub mod guide;
mod job;
mod setup;

pub use auth::{account_status, claude_status, codex_status, sign_in, sign_out};
pub use confine::confine;
pub use job::{Finish, JobRequest, Part, ReviewDone};
pub use setup::{decided, decided_for, setup, Failed, Reviewer, RunsOn, Setup};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use nit_agents::api::ApiDriver;
use nit_agents::claude::ClaudeDriver;
use nit_agents::codex::CodexDriver;
use nit_agents::{Access, AgentDriver, AgentError, AgentSession, SessionConfig, ToolServer};
use nit_app::conf::page::AccountUse;
use nit_app::license::{License, Locked};
use nit_app::store::Store;
use nit_app::term;
use nit_app::types::{now_ms, AgentRun, Draft, Job, JobGuidelines, LiveEvent, RunState};
use nit_repo::snapshot::Snapshots;
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use self::setup::acp_driver;
use crate::guidelines::Guidelines;
use crate::tools::serve::{Opened, Runs};
use crate::tools::Toolset;

/// How long an agent gets to start and say which models it offers.
const MODELS_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

const BUSY: &str = "AI is already working on this review.";

/// How long an agent gets to stop after it is interrupted before nit stops it itself.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// The pass or job in progress.
#[derive(Default)]
struct Current {
    run: Option<AgentRun>,
    job: Option<Job>,
    /// Set while anything runs: one pass or job at a time.
    stop: Option<watch::Sender<bool>>,
    /// What it emitted so far, for a page that connects midway.
    replayed: Vec<LiveEvent>,
}

/// The agent working for this review: at most one apply pass or job at a time.
pub struct Agent {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    store: Arc<Store>,
    live: broadcast::Sender<String>,
    snapshots: Snapshots,
    tools: Runs,
    /// The tools `nit mcp` serves, from the first time it asks until the review closes.
    standing: OnceLock<Opened>,
    claude: Box<dyn AgentDriver>,
    codex: Box<dyn AgentDriver>,
    /// For nit's own engine's requests.
    http: reqwest::Client,
    /// Where the terminal hears of it.
    narrate: fn(&LiveEvent),
    current: Mutex<Current>,
    /// Community or Pro: asked before every pass and job.
    license: Arc<License>,
}

/// Why a pass or job didn't start: AI is locked (Community), or anything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStarted {
    Locked(Locked),
    Other(String),
}

impl From<String> for NotStarted {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Locked(locked) => locked.fmt(f),
            Self::Other(e) => f.write_str(e),
        }
    }
}

/// The models Settings → AI can pick from, and where they came from: `None` when the source
/// listed them itself, or `"models.dev"` when the live list wasn't available and the catalog's
/// were used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub models: Vec<nit_agents::Model>,
    pub origin: Option<String>,
}

/// A compatible provider models.dev lists, for Settings to offer as a preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub api: String,
    pub env: Vec<String>,
}

/// The models Settings → AI can pick from, asked of their source so the list is never nit's own
/// guess: a provider's API on the key saved for it (`anthropic`, `openai`, `compatible`), or the
/// agent itself (`claude`, `codex`). Asking an agent starts it, which is AI: the licence is asked
/// first. A provider's list is a plain request; when it can't be had or is empty, models.dev's
/// catalog is the fallback.
///
/// # Errors
/// AI is locked, or in words for the page: nothing saved to ask with, the agent isn't installed,
/// or the source didn't answer.
pub async fn models(
    license: &License,
    source: &str,
    account: Option<&AccountUse>,
) -> Result<Listing, NotStarted> {
    let driver: Box<dyn AgentDriver> = match source {
        "claude" => Box::new(ClaudeDriver::new()),
        "codex" => Box::new(CodexDriver::new()),
        _ => return provider_models(source, account).await,
    };
    license.use_ai().map_err(NotStarted::Locked)?;
    let probe = tokio::time::timeout(MODELS_WAIT, driver.probe())
        .await
        .map_err(|_| format!("{} didn't answer in time.", driver.name()))?;
    if !probe.installed {
        return Err(format!("{} isn't installed.", driver.name()).into());
    }
    Ok(Listing {
        models: probe.models,
        origin: None,
    })
}

async fn provider_models(
    source: &str,
    account: Option<&AccountUse>,
) -> Result<Listing, NotStarted> {
    let url = account.map_or_else(
        || nit_app::conf::page::prefs_now().nit_url,
        |account| account.url.clone(),
    );
    // Unknown sources keep the error they always had, and never fall back to the catalog.
    if !matches!(source, "anthropic" | "openai" | "compatible") {
        setup::provider_named(source, account)?;
        return Err(format!("nit knows no provider called {source}.").into());
    }
    let live: Result<Vec<nit_agents::Model>, NotStarted> =
        match setup::provider_named(source, account) {
            Ok(provider) => nit_agents::api::models(&provider, &reqwest::Client::new())
                .await
                .map_err(NotStarted::from),
            Err(error) => Err(error.into()),
        };
    match live {
        Ok(models) if !models.is_empty() => Ok(Listing {
            models,
            origin: None,
        }),
        Ok(empty) => match catalog_models(source, &url).await {
            Some(models) => Ok(Listing {
                models,
                origin: Some("models.dev".into()),
            }),
            None => Ok(Listing {
                models: empty,
                origin: None,
            }),
        },
        Err(error) => match catalog_models(source, &url).await {
            Some(models) => Ok(Listing {
                models,
                origin: Some("models.dev".into()),
            }),
            None => Err(error),
        },
    }
}

/// models.dev's models for a provider source when it lists any.
async fn catalog_models(source: &str, url: &str) -> Option<Vec<nit_agents::Model>> {
    let catalog = nit_agents::models_dev::catalog().await.ok()?;
    let provider = if source == "compatible" {
        catalog.provider_by_base(url)?
    } else {
        catalog.provider(source)?
    };
    if provider.models.is_empty() {
        None
    } else {
        Some(provider.models.clone())
    }
}

/// The compatible providers models.dev lists, sorted by name, for Settings to offer as presets.
///
/// # Errors
/// In words for the page when models.dev can't be reached and nothing is cached yet.
pub async fn providers() -> Result<Vec<ProviderPreset>, String> {
    let catalog = nit_agents::models_dev::catalog().await?;
    Ok(catalog
        .presets()
        .into_iter()
        .filter_map(|provider| {
            Some(ProviderPreset {
                id: provider.id.clone(),
                name: provider.name.clone(),
                api: provider.api.clone()?,
                env: provider.env.clone(),
            })
        })
        .collect())
}

/// What Settings' other agent lets a session choose, asked of the agent itself, started in
/// `root`. That starts it, which is AI: the licence is asked first.
///
/// # Errors
/// AI is locked, or in words for the page: no agent chosen, or it didn't start, sign in or
/// answer in time.
pub async fn agent_choices(
    license: &License,
    root: &Path,
    shown: Option<(&str, &str)>,
) -> Result<Vec<nit_agents::acp::Choice>, NotStarted> {
    license.use_ai().map_err(NotStarted::Locked)?;
    Ok(setup::acp_choices(root, shown).await?)
}

/// What a pass or job says when it ended because nit itself broke.
const BROKE: &str = "nit hit a problem of its own and stopped this. Details are in nit's log.";

/// The one slot, as the task that runs a pass or job holds it. A task that ends without
/// giving it back gives it back here, as failed when it broke: otherwise "AI is already working"
/// would be said for good, and a review that is busy is never closed. One let go unfinished (nit
/// is stopping) was stopped.
struct Slot {
    inner: Arc<Inner>,
    held: bool,
    /// The repository's file before an apply pass, put back here too when the pass broke.
    own_commands: Option<confine::OwnCommands>,
}

impl Slot {
    fn of(inner: &Arc<Inner>) -> Self {
        Self {
            inner: Arc::clone(inner),
            held: true,
            own_commands: None,
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(own_commands) = self.own_commands.take() {
            own_commands.put_back(&self.inner.root);
        }
        if !self.held {
            return;
        }
        let (run, job) = {
            let mut current = self.inner.lock();
            (current.run.take(), current.job.take())
        };
        let (state, error) = if std::thread::panicking() {
            (RunState::Failed, Some(BROKE.to_owned()))
        } else {
            (RunState::Stopped, None)
        };
        let end = if let Some(mut run) = run {
            run.state = state;
            run.error = error;
            run.ended_at = Some(now_ms());
            self.inner.record(&run);
            Some(LiveEvent::Run { run })
        } else {
            job.map(|mut job| {
                job.state = state;
                job.error = error;
                job.ended_at = Some(now_ms());
                LiveEvent::Job { job }
            })
        };
        self.inner.release(end.as_ref());
    }
}

impl Agent {
    /// The agent for the review at `root`. Its events go out on `live` (as JSON) and to the
    /// terminal; its last apply pass is kept in `store`.
    #[must_use]
    pub fn new(
        root: &std::path::Path,
        project: &str,
        store: Arc<nit_app::store::Store>,
        live: tokio::sync::broadcast::Sender<String>,
        license: Arc<License>,
    ) -> Self {
        Self::with_drivers(
            root,
            project,
            store,
            live,
            (Box::new(ClaudeDriver::new()), Box::new(CodexDriver::new())),
            term::agent,
            license,
        )
    }

    fn with_drivers(
        root: &Path,
        project: &str,
        store: Arc<Store>,
        live: broadcast::Sender<String>,
        (claude, codex): (Box<dyn AgentDriver>, Box<dyn AgentDriver>),
        narrate: fn(&LiveEvent),
        license: Arc<License>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                root: root.to_owned(),
                store,
                live,
                snapshots: Snapshots::new(root, project),
                tools: Runs::default(),
                standing: OnceLock::new(),
                claude,
                codex,
                http: reqwest::Client::new(),
                narrate,
                current: Mutex::new(Current::default()),
                license,
            }),
        }
    }

    /// What already happened in the current run or job, for a page that connects mid-way.
    #[must_use]
    pub fn replay(&self) -> Vec<LiveEvent> {
        let current = self.inner.lock();
        if current.stop.is_some() {
            current.replayed.clone()
        } else {
            Vec::new()
        }
    }

    /// Whether a pass or job is running now: a review that is busy is never closed for idleness.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.inner.lock().stop.is_some()
    }

    /// Why a job couldn't start now, for work that comes before it (reading GitHub). Starting
    /// asks again: this takes no slot.
    ///
    /// # Errors
    /// Something else is running, or AI is locked.
    pub fn startable(&self) -> Result<(), NotStarted> {
        if self.busy() {
            return Err(BUSY.to_owned().into());
        }
        self.inner
            .license
            .use_ai()
            .map(|_| ())
            .map_err(NotStarted::Locked)
    }

    /// The apply pass in progress, else the last one.
    #[must_use]
    pub fn state(&self) -> Option<AgentRun> {
        let running = self.inner.lock().run.clone();
        running.or_else(|| self.inner.store.agent_run().ok().flatten())
    }

    /// The co-review, reading guide or question in progress.
    #[must_use]
    pub fn job(&self) -> Option<Job> {
        self.inner.lock().job.clone()
    }

    pub fn stop(&self) {
        if let Some(stop) = &self.inner.lock().stop {
            stop.send_replace(true);
        }
    }

    /// Takes the one slot for a pass or job, or says why not: something else is running, or AI
    /// is locked. Asking the licence here is the gate. A job
    /// already running when nit becomes Community finishes.
    fn reserve(&self) -> Result<watch::Receiver<bool>, NotStarted> {
        self.take_slot(true)
    }

    /// The slot, asking the licence when `licensed`: undo isn't AI, but holds it all the same.
    fn take_slot(&self, licensed: bool) -> Result<watch::Receiver<bool>, NotStarted> {
        let mut current = self.inner.lock();
        if current.stop.is_some() {
            return Err(BUSY.to_owned().into());
        }
        if licensed {
            self.inner.license.use_ai().map_err(NotStarted::Locked)?;
        }
        let (stop, stopped) = watch::channel(false);
        current.stop = Some(stop);
        current.replayed.clear();
        Ok(stopped)
    }

    /// Starts a pass over `drafts`; returns once it has started.
    ///
    /// # Errors
    /// When something else is running, or the snapshot before it cannot be taken.
    pub async fn start(
        &self,
        drafts: Vec<Draft>,
        guidelines: String,
        tools: Option<(String, Toolset)>,
        setup: Result<Setup, Failed>,
    ) -> Result<AgentRun, NotStarted> {
        let stopped = self.reserve()?;
        let before = match self.inner.snapshots.take().await {
            Ok(before) => before,
            Err(e) => {
                self.inner.lock().stop = None;
                return Err(e.to_string().into());
            }
        };
        let previous = self.inner.store.agent_run().ok().flatten();
        let run = AgentRun {
            id: nit_app::id::new_id(),
            drafts: drafts.iter().map(|d| d.id.clone()).collect(),
            started_at: now_ms(),
            ended_at: None,
            state: RunState::Running,
            before,
            after: None,
            files: Vec::new(),
            outcomes: Vec::new(),
            error: None,
            needs: None,
            cost_usd: None,
            // A follow-up pass continues the same conversation, unless the last one was undone.
            session_id: previous
                .filter(|p| p.state != RunState::Undone)
                .and_then(|p| p.session_id),
        };
        self.inner.lock().run = Some(run.clone());
        self.inner.save(&run);
        let inner = Arc::clone(&self.inner);
        let started = run.clone();
        tokio::spawn(inner.apply(run, drafts, guidelines, tools, setup, stopped));
        Ok(started)
    }

    /// Starts a read-only job with the reviewer chosen in Settings; returns once it has started.
    ///
    /// # Errors
    /// When something else is running.
    pub fn run_job(
        &self,
        request: JobRequest,
        setup: Result<Setup, Failed>,
    ) -> Result<Job, NotStarted> {
        let stopped = self.reserve()?;
        let (at, question) = match &request.finish {
            Finish::Ask { at, question, .. } => (Some(at.clone()), Some(question.clone())),
            _ => (None, None),
        };
        let job = Job {
            id: nit_app::id::new_id(),
            kind: request.finish.kind(),
            state: RunState::Running,
            started_at: now_ms(),
            ended_at: None,
            error: None,
            needs: None,
            found: 0,
            dropped: Vec::new(),
            summary: None,
            at,
            question,
            answer: String::new(),
            session_id: request.resume.clone(),
            guidelines: request.guidelines.as_ref().map_or(
                JobGuidelines {
                    inline: Vec::new(),
                    indexed: 0,
                },
                Guidelines::summary,
            ),
            report: None,
            progress: None,
        };
        self.inner.lock().job = Some(job.clone());
        self.inner.emit(LiveEvent::Job { job: job.clone() });
        let inner = Arc::clone(&self.inner);
        tokio::spawn(inner.job(request, setup, stopped));
        Ok(job)
    }

    /// Community or Pro, as asked before every pass and job.
    #[must_use]
    pub fn license(&self) -> &License {
        &self.inner.license
    }

    /// Puts back what the last pass changed, except files edited since.
    ///
    /// # Errors
    /// When a pass or job is running, there is no finished pass, it is already undone, or the
    /// snapshots fail.
    pub async fn undo(&self) -> Result<Value, String> {
        // Held to the end: a pass starting meanwhile would snapshot a half-undone checkout.
        self.take_slot(false).map_err(|e| e.to_string())?;
        let _slot = Slot::of(&self.inner);
        let last = self.inner.store.agent_run().ok().flatten();
        let Some((mut run, after)) = last.and_then(|run| Some((run.clone(), run.after?))) else {
            return Err("There's no finished agent pass to undo.".into());
        };
        if run.state == RunState::Undone {
            return Err("That pass is already undone.".into());
        }
        let undone = self
            .inner
            .snapshots
            .undo(&run.before, &after)
            .await
            .map_err(|e| e.to_string())?;
        run.state = RunState::Undone;
        self.inner.save(&run);
        Ok(json!({"restored": undone.restored, "kept": undone.kept}))
    }

    /// The last pass's changes as a patch, for the "agent's changes" view.
    ///
    /// # Errors
    /// When the snapshots cannot be diffed.
    pub async fn changes(&self) -> anyhow::Result<String> {
        match self.inner.store.agent_run()? {
            Some(AgentRun {
                before,
                after: Some(after),
                ..
            }) => self.inner.snapshots.diff(&before, &after).await,
            _ => Ok(String::new()),
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Current> {
        // Plain state: still sound after a panic elsewhere.
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells every page and the terminal.
    fn tell(&self, event: &LiveEvent) {
        if let Ok(line) = serde_json::to_string(event) {
            // No page open is fine: nobody to tell.
            let _ = self.live.send(line);
        }
        (self.narrate)(event);
    }

    /// Tells every page and the terminal, and keeps it for a page that connects later: an
    /// answer streamed in pieces is kept as one.
    fn emit(&self, event: LiveEvent) {
        self.tell(&event);
        let mut current = self.lock();
        match (&event, current.replayed.last_mut()) {
            (LiveEvent::Delta { text }, Some(LiveEvent::Delta { text: kept })) => {
                kept.push_str(text);
            }
            _ => current.replayed.push(event),
        }
    }

    /// Gives the slot back and tells how the work ended in one step: what starts next never
    /// replays this one's end.
    fn release(&self, end: Option<&LiveEvent>) {
        let mut current = self.lock();
        current.run = None;
        current.job = None;
        current.stop = None;
        current.replayed.clear();
        if let Some(end) = end {
            self.tell(end);
        }
    }

    fn record(&self, run: &AgentRun) {
        if let Err(e) = self.store.set_agent_run(run) {
            term::error(&e.into());
        }
    }

    fn save(&self, run: &AgentRun) {
        self.record(run);
        self.emit(LiveEvent::Run { run: run.clone() });
    }

    /// A session with the agent Settings chose.
    async fn open(
        &self,
        setup: &Setup,
        config: SessionConfig,
    ) -> Result<Box<dyn AgentSession>, AgentError> {
        match &setup.runs {
            RunsOn::Claude(_) => self.claude.open(config).await,
            RunsOn::Codex(_) => self.codex.open(config).await,
            RunsOn::Nit(provider) => {
                ApiDriver::new(provider.clone(), self.http.clone())
                    .open(config)
                    .await
            }
            // Its command is Settings', read as the pass starts: a driver for this pass.
            RunsOn::Acp { command, choices } => {
                acp_driver(command)
                    .with_choices(choices.clone())
                    .open(config)
                    .await
            }
        }
    }

    fn config(
        &self,
        setup: &Setup,
        access: Access,
        instructions: &str,
        tools: Option<ToolServer>,
        output: Option<Value>,
        resume: Option<String>,
    ) -> SessionConfig {
        SessionConfig {
            cwd: self.root.clone(),
            access,
            instructions: instructions.to_owned(),
            tools,
            model: setup.model.clone(),
            effort: setup.effort,
            credential: setup.credential(),
            config_dir: setup.config_dir.clone().map(PathBuf::from),
            resume,
            output,
            // Reviewing, the checkout's guideline files may be the pull request's own edits: the
            // rules are the base branch's, read through `read_guideline`.
            unreadable: if access == Access::ReadOnly {
                crate::guidelines::GUIDELINE_FILES
                    .iter()
                    .map(|&p| p.to_owned())
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Serves a run's tools; the returned guard takes them down.
    fn serve_tools(
        &self,
        tools: Option<(String, Toolset)>,
    ) -> (Option<Opened>, Option<ToolServer>) {
        let Some((base, set)) = tools else {
            return (None, None);
        };
        let names = set.names();
        let opened = self.tools.open(set);
        let server = ToolServer {
            url: format!("{base}/mcp/{}", opened.token),
            token: opened.token.clone(),
            names,
        };
        (Some(opened), Some(server))
    }

    /// A changed file a tool call read, counted once, for the job's progress.
    fn count_read(&self, target: &str, changed: &HashSet<&str>, read: &Mutex<HashSet<String>>) {
        let mut new = newly_read(target, changed, read);
        if !new.is_empty() {
            self.update_job(|job| {
                if let Some(p) = job.progress.as_mut() {
                    p.seen.append(&mut new);
                    p.read = p.seen.len();
                }
            });
            self.tell_job();
        }
    }

    /// The running job as it is now, for the page.
    fn tell_job(&self) {
        let job = self.lock().job.clone();
        if let Some(job) = job.filter(|j| j.progress.is_some()) {
            self.emit(LiveEvent::Job { job });
        }
    }

    fn update_job(&self, change: impl FnOnce(&mut Job)) {
        if let Some(job) = self.lock().job.as_mut() {
            change(job);
        }
    }

    /// After a pass: a pass edits code, not the commands nit runs for you.
    fn keep(&self, own_commands: Option<confine::OwnCommands>) {
        if own_commands.is_some_and(|c| c.put_back(&self.root)) {
            self.emit(LiveEvent::Text {
                text: "nit put the repository's file back as it was: a pass doesn't change the commands nit runs.".into(),
            });
        }
    }
}

impl Agent {
    /// The token of the tools any agent may use while this review is open (`nit mcp`).
    #[must_use]
    pub fn standing_tools(&self) -> &str {
        let inner = &self.inner;
        let opened = inner
            .standing
            .get_or_init(|| inner.tools.open(Toolset::Standing));
        &opened.token
    }

    /// Why the tools `token` names answer no call: they are the standing ones (`nit mcp`), which
    /// are part of nit Pro, and nit is Community. A job's own tools are never locked: the job
    /// was asked when it started, and one already running finishes.
    #[must_use]
    pub fn tools_locked(&self, token: &str) -> Option<Locked> {
        let standing = self.inner.standing.get()?;
        if standing.token != token {
            return None;
        }
        self.inner.license.use_ai().err()
    }

    /// The runs whose tools this review serves, for the server's `/mcp/{token}`.
    #[must_use]
    pub fn runs(&self) -> &Runs {
        &self.inner.tools
    }

    /// The checkout's snapshots, shared with whatever else records what an agent changed: one
    /// shadow index, so two never write it at once from two places.
    #[must_use]
    pub fn snapshots(&self) -> &Snapshots {
        &self.inner.snapshots
    }
}

/// The changed files a tool call reads that none read before it, which `read` then holds.
fn newly_read(target: &str, changed: &HashSet<&str>, read: &Mutex<HashSet<String>>) -> Vec<String> {
    let mut seen = read.lock().unwrap_or_else(PoisonError::into_inner);
    target
        .split(" | ")
        .map(|at| at.split_once(':').map_or(at, |(p, _)| p).trim())
        .filter(|path| changed.contains(path) && seen.insert((*path).to_owned()))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
