//! Plugins: `~/.config/nit/plugins/<name>/plugin.lua`, Luau files that add commands to nit.
//!
//! nit reads what each one declares without running it (`spec.rs`), and loads it the first time
//! one of its commands runs, in its own VM on its own thread (`worker.rs`). A command's outcome
//! becomes a [`PluginRun`] the page shows in the status bar: how it's going, then why it couldn't.

mod check;
mod core;
pub mod forge;
mod http;
mod process;
mod repo;
mod source;
mod spec;
mod worker;

pub use source::{AddPlugin, Installed, PluginManager, PluginSummary, SourceInfo, Update};

/// Whether `name` can name a plugin folder: no slashes and not hidden.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    spec::plain_name(name)
}

use nit_app::types::{now_ms, PluginFault, PluginFaultKind, PluginRun, PluginRunState};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

pub use check::{CheckFinding, CheckInput};
pub use forge::ForgeError;
pub use spec::{Check, Command, Forge, Scanner, Spec, When};
use worker::{
    CheckFailure, CheckJob, CommandJob, ForgeJob, Host, Outcome, Reason, ScanArgsJob, Source, Stop,
    Work, Worker,
};

/// Lines kept of each plugin's log.
const LOG_LINES: usize = 500;

pub struct Limits {
    /// A command that shows no progress is stopped after this.
    pub command: Duration,
    /// This many crashes within `crash_window` turn a plugin off.
    pub crashes: usize,
    pub crash_window: Duration,
    /// Each plugin's VM.
    pub memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            command: Duration::from_secs(30),
            crashes: 3,
            crash_window: Duration::from_secs(60),
            memory: 32 << 20,
        }
    }
}

/// What the page needs of a plugin to offer its commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "testing", derive(ts_rs::TS))]
pub struct PluginInfo {
    pub name: String,
    pub label: String,
    pub version: String,
    pub description: String,
    pub state: PluginState,
    /// Why it's broken, or why nit turned it off.
    pub error: Option<String>,
    /// When nit turned it off for failing too often.
    pub off_at: Option<i64>,
    /// Commands left out of its spec, and why.
    pub problems: Vec<String>,
    pub commands: Vec<Command>,
    /// The defaults each `nit.options { key = value }` declares, for editing in Settings.
    #[cfg_attr(feature = "testing", ts(type = "Record<string, unknown>"))]
    pub options: BTreeMap<String, serde_json::Value>,
    /// The values saved for its options in config.toml ([plugins.<name>.options]), filled by the
    /// server; defaults stay in `options`.
    #[cfg_attr(feature = "testing", ts(type = "Record<string, unknown>"))]
    pub values: BTreeMap<String, serde_json::Value>,
    /// What the plugin adds: commands, checks, forges or scanners.
    pub kinds: Vec<PluginKind>,
    /// Bundled with nit: it has no folder, and its scanner is turned on and off under Security.
    pub core: bool,
}

/// A kind of thing a plugin adds, as Settings labels and filters its card with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "testing", derive(ts_rs::TS))]
pub enum PluginKind {
    Command,
    Check,
    Forge,
    Scanner,
}

fn kinds_of(spec: Option<&Spec>) -> Vec<PluginKind> {
    let Some(spec) = spec else {
        return Vec::new();
    };
    [
        (!spec.commands.is_empty(), PluginKind::Command),
        (!spec.checks.is_empty(), PluginKind::Check),
        (!spec.forges.is_empty(), PluginKind::Forge),
        (!spec.scanners.is_empty(), PluginKind::Scanner),
    ]
    .into_iter()
    .filter_map(|(has, kind)| has.then_some(kind))
    .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "testing", derive(ts_rs::TS))]
pub enum PluginState {
    On,
    /// It crashed too often.
    Off,
    /// You turned it off: `on = false` under `[plugins.<name>]` in config.toml.
    Disabled,
    /// Its spec can't be read.
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "testing", derive(ts_rs::TS), ts(rename = "PluginLogLine"))]
pub struct LogLine {
    pub at: i64,
    /// What the plugin said it is, of the levels the prelude's `ctx:log` takes.
    #[cfg_attr(
        feature = "testing",
        ts(type = "\"debug\" | \"info\" | \"warn\" | \"error\"")
    )]
    pub level: String,
    pub command: Option<String>,
    /// The run that wrote it, and the trace that run is part of: the page's span for it.
    pub run: Option<String>,
    pub trace: Option<String>,
    pub text: String,
}

/// Whose a log line is: none for `print` and the plugin's loading.
#[derive(Default)]
struct Of {
    command: Option<String>,
    run: Option<String>,
    trace: Option<String>,
}

impl Of {
    fn run(run: &PluginRun) -> Self {
        Of {
            command: Some(run.command.clone()),
            run: Some(run.id.clone()),
            trace: Some(run.trace_id.clone()),
        }
    }
}

/// What a plugin command can see of the review it was started from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewContext {
    /// The checkout's path.
    pub repo: String,
    /// The branch under review.
    pub branch: String,
    /// What it is compared with.
    pub base: String,
    /// The merge base of the two.
    pub merge_base: String,
    /// The paths the change touches.
    pub files: Vec<String>,
}

/// Where a run's changes go: the page that started it.
pub type Publish = Arc<dyn Fn(&PluginRun) + Send + Sync>;

pub struct Plugins {
    dir: PathBuf,
    limits: Limits,
    open_url: Box<dyn Fn(String) + Send + Sync>,
    /// Where a line goes for `nit --debug`: the server's own log.
    print: Box<dyn Fn(&str) + Send + Sync>,
    /// `nit --debug` is watching: every log line, effect and page span is printed too.
    debug: AtomicBool,
    me: Weak<Plugins>,
    /// Whether your config has a plugin on; every one is until it's set.
    switch: OnceLock<Box<IsOn>>,
    /// Values for a plugin's options, by plugin name.
    options: OnceLock<Box<OptionsOf>>,
    /// Specs of the plugins bundled with nit, read once.
    core_specs: OnceLock<HashMap<String, Spec>>,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Each plugin's spec, read again when its file changes.
    specs: HashMap<String, Read>,
    /// Loaded plugins, with the spec they were loaded from.
    workers: HashMap<String, ([u8; 32], Worker)>,
    crashes: HashMap<String, VecDeque<Instant>>,
    /// Plugins nit turned off for crashing, with when.
    off: HashMap<String, i64>,
    logs: HashMap<String, VecDeque<LogLine>>,
    runs: HashMap<String, Live>,
    /// Checks running now, and the review each belongs to.
    checks_live: Vec<(String, Arc<Stop>)>,
}

struct Read {
    hash: [u8; 32],
    spec: Result<Spec, String>,
}

struct Live {
    run: PluginRun,
    review: String,
    stop: Arc<Stop>,
    publish: Publish,
}

/// Why a command can't be started at all (it isn't there to start).
#[derive(Debug, PartialEq, Eq)]
pub struct NoCommand(pub String);

impl Plugins {
    /// Plugins in `dir`, one folder each. `open_url` opens a web address in your browser; `print`
    /// writes a line to the server's log, for `nit --debug`.
    pub fn new(
        dir: PathBuf,
        limits: Limits,
        open_url: impl Fn(String) + Send + Sync + 'static,
        print: impl Fn(&str) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Plugins {
            dir,
            limits,
            open_url: Box::new(open_url),
            print: Box::new(print),
            debug: AtomicBool::new(false),
            me: me.clone(),
            switch: OnceLock::new(),
            options: OnceLock::new(),
            core_specs: OnceLock::new(),
            inner: Mutex::default(),
        })
    }

    /// `plugins/` beside your config.toml.
    #[must_use]
    pub fn dir_for_user() -> PathBuf {
        let config = nit_app::conf::file::user_config_path();
        config
            .parent()
            .map_or_else(|| PathBuf::from("plugins"), |d| d.join("plugins"))
    }

    /// Where your config says whether a plugin is on (`[plugins.<name>] on`), asked each time.
    /// Set once; until then every plugin is on.
    pub fn follow(&self, is_on: impl Fn(&str) -> bool + Send + Sync + 'static) {
        let _ = self.switch.set(Box::new(is_on));
    }

    /// Where your config keeps a plugin's option values (`[plugins.<name>.options]`), asked each
    /// time a plugin starts.
    pub fn follow_options(
        &self,
        options: impl Fn(&str) -> serde_json::Map<String, serde_json::Value> + Send + Sync + 'static,
    ) {
        let _ = self.options.set(Box::new(options));
    }

    fn is_on(&self, name: &str) -> bool {
        self.switch.get().is_none_or(|is_on| is_on(name))
    }

    fn options_of(&self, name: &str) -> serde_json::Map<String, serde_json::Value> {
        self.options
            .get()
            .map_or_else(serde_json::Map::new, |options| options(name))
    }

    /// The folder plugins are found in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `name`'s folder, when it is one of your plugins: a name can't reach outside the plugins folder.
    #[must_use]
    pub fn folder_of(&self, name: &str) -> Option<PathBuf> {
        let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\']);
        let folder = self.dir.join(name);
        (plain && spec::has_entry(&folder)).then_some(folder)
    }

    /// `name`'s file, with the line its error is on when it can't be read; line 1 otherwise.
    #[must_use]
    pub fn source_of(&self, name: &str) -> Option<(PathBuf, u32)> {
        let folder = self.folder_of(name)?;
        let error = self
            .list()
            .into_iter()
            .find(|p| p.name == name && p.state != PluginState::Off)
            .and_then(|p| p.error);
        if let Some((relative, line)) = error.and_then(|e| error_location(&e, name)) {
            let relative = Path::new(&relative);
            if relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                let Ok(root) = std::fs::canonicalize(&folder) else {
                    return None;
                };
                let file = folder.join(relative);
                let resolved = std::fs::canonicalize(&file).ok()?;
                if resolved.starts_with(root) && resolved.is_file() {
                    return Some((file, line));
                }
            }
        }
        Some((folder.join("plugin.lua"), 1))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Every plugin, its spec read again where its file changed.
    pub fn list(&self) -> Vec<PluginInfo> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| spec::has_entry(&e.path()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        let mut inner = self.inner();
        inner.specs.retain(|n, _| names.contains(n));
        // A bundled plugin has no folder here: its thread stays, with any call it is answering.
        inner
            .workers
            .retain(|n, _| names.contains(n) || core::find(n).is_some());
        names
            .iter()
            .filter_map(|name| {
                self.refresh(&mut inner, name);
                let read = inner.specs.get(name)?;
                let off_at = inner.off.get(name).copied();
                let (state, error, spec) = match &read.spec {
                    Err(why) if self.is_on(name) => (PluginState::Broken, Some(why.clone()), None),
                    Err(why) => (PluginState::Disabled, Some(why.clone()), None),
                    Ok(spec) if !self.is_on(name) => (PluginState::Disabled, None, Some(spec)),
                    Ok(spec) if off_at.is_some() => (
                        PluginState::Off,
                        Some(stopped_fault(&label(name), self.limits.crashes).message),
                        Some(spec),
                    ),
                    Ok(spec) => (PluginState::On, None, Some(spec)),
                };
                Some(PluginInfo {
                    name: name.clone(),
                    label: label(name),
                    version: spec.map_or_default(|s| s.version.clone()),
                    description: spec.map_or_default(|s| s.description.clone()),
                    state,
                    error,
                    off_at,
                    problems: spec.map_or_default(|s| s.problems.clone()),
                    commands: spec.map_or_default(|s| s.commands.clone()),
                    options: spec.map_or_default(|s| s.options.clone()),
                    values: BTreeMap::new(),
                    kinds: kinds_of(spec),
                    core: false,
                })
            })
            .collect()
    }

    /// The plugins bundled with nit, in their order, named by the scanner or forge each adds.
    pub fn core_plugins(&self) -> Vec<PluginInfo> {
        let specs = self.core_specs();
        let inner = self.inner();
        core::CORE
            .iter()
            .filter_map(|plugin| {
                let spec = specs.get(plugin.name)?;
                let off_at = inner.off.get(plugin.name).copied();
                let named = spec.scanners.first().map(|s| s.name.clone());
                let label = named
                    .or_else(|| spec.forges.first().map(|f| f.title.clone()))
                    .unwrap_or_else(|| label(plugin.name));
                Some(PluginInfo {
                    name: plugin.name.to_string(),
                    state: if off_at.is_some() {
                        PluginState::Off
                    } else {
                        PluginState::On
                    },
                    error: off_at.map(|_| stopped_fault(&label, self.limits.crashes).message),
                    label,
                    version: spec.version.clone(),
                    description: spec.description.clone(),
                    off_at,
                    problems: spec.problems.clone(),
                    commands: spec.commands.clone(),
                    options: spec.options.clone(),
                    values: BTreeMap::new(),
                    kinds: kinds_of(Some(spec)),
                    core: true,
                })
            })
            .collect()
    }

    /// The security scanners your plugins add, from those that are on, by their spec as it is
    /// now.
    pub fn scanners(&self) -> Vec<Scanner> {
        let on: Vec<String> = self
            .list()
            .into_iter()
            .filter(|p| p.state == PluginState::On)
            .map(|p| p.name)
            .collect();
        let inner = self.inner();
        on.iter()
            .filter_map(|name| inner.specs.get(name)?.spec.as_ref().ok())
            .flat_map(|spec| spec.scanners.clone())
            .collect()
    }

    /// The security scanners bundled with nit, in their order.
    pub fn core_scanners(&self) -> Vec<Scanner> {
        let specs = self.core_specs();
        core::CORE
            .iter()
            .filter_map(|plugin| specs.get(plugin.name))
            .flat_map(|spec| spec.scanners.clone())
            .collect()
    }

    /// Resolves the scanners whose arguments are a Lua function, by running that function in
    /// the plugin's worker with its options and the checkout. A scanner whose function fails or
    /// times out is left out and its error goes to the plugin's log.
    pub async fn resolve_scanners(&self, scanners: Vec<Scanner>, root: &str) -> Vec<Scanner> {
        let review = Arc::new(ReviewContext {
            repo: root.to_string(),
            branch: String::new(),
            base: String::new(),
            merge_base: String::new(),
            files: vec![],
        });
        let mut out = Vec::with_capacity(scanners.len());
        for mut scanner in scanners {
            if !scanner.dynamic_args {
                out.push(scanner);
                continue;
            }
            let plugin = scanner
                .id
                .split_once('.')
                .map_or_else(|| scanner.id.clone(), |(plugin, _)| plugin.to_string());
            let stop = Arc::new(Stop::default());
            worker::stop_at(Instant::now() + self.limits.command, &stop);
            let (reply, answer) = tokio::sync::oneshot::channel();
            let job = Work::ScanArgs(ScanArgsJob {
                scan: scanner.id.clone(),
                stop,
                reply,
                review: Some(Arc::clone(&review)),
            });
            let sent = {
                let mut inner = self.inner();
                self.send(&mut inner, &plugin, job)
            };
            let resolved = match sent {
                Err(why) => Err(CheckFailure::Failed(why)),
                Ok(()) => answer.await.unwrap_or(Err(CheckFailure::Cancelled)),
            };
            match resolved {
                Ok(args) => {
                    let program = scanner.command.first().cloned().unwrap_or_default();
                    scanner.command = vec![program];
                    scanner.command.extend(args);
                    scanner.dynamic_args = false;
                    out.push(scanner);
                }
                Err(failure) => {
                    self.report_failure(&plugin, &scanner.name, &scanner.id, failure);
                }
            }
        }
        out
    }

    /// Forges from active plugins and bundled core plugins, in that order.
    pub fn forges(&self) -> Vec<Forge> {
        let core_specs = self.core_specs();
        let mut out: Vec<Forge> = core::CORE
            .iter()
            .filter_map(|plugin| core_specs.get(plugin.name))
            .flat_map(|spec| spec.forges.clone())
            .collect();
        let on: Vec<String> = self
            .list()
            .into_iter()
            .filter(|p| p.state == PluginState::On)
            .map(|p| p.name)
            .collect();
        let inner = self.inner();
        out.extend(
            on.iter()
                .filter_map(|name| inner.specs.get(name)?.spec.as_ref().ok())
                .flat_map(|spec| spec.forges.clone()),
        );
        out
    }

    /// The forge that handles `host`, by its host patterns, from active plugins and bundled
    /// ones.
    #[must_use]
    pub fn forge_for(&self, host: &str) -> Option<Forge> {
        self.forges().into_iter().find(|forge| {
            forge
                .hosts
                .iter()
                .any(|pattern| host_matches(pattern, host))
        })
    }

    /// Calls method `M` on the forge that handles `host`, and reads its answer as `M`'s output.
    ///
    /// # Errors
    ///
    /// [`ForgeError::NotProvided`] when no forge handles the host or it doesn't provide `M`;
    /// otherwise what the plugin raised, an answer `M` doesn't return, or the plugin failing.
    pub async fn forge<M: forge::Method>(
        &self,
        host: &str,
        input: &M::Input,
        context: Arc<ReviewContext>,
    ) -> Result<M::Output, ForgeError> {
        let args = serde_json::to_value(input)
            .map_err(|e| ForgeError::Failed(format!("{}'s input: {e}", M::NAME)))?;
        let answer = self.call_forge(host, M::NAME, args, context).await?;
        forge::answer::<M>(answer)
    }

    /// Calls `method` on the forge that handles `host`, with `args` as a JSON value passed to
    /// the Lua callback and its return value back as JSON.
    async fn call_forge(
        &self,
        host: &str,
        method: &str,
        args: serde_json::Value,
        context: Arc<ReviewContext>,
    ) -> Result<serde_json::Value, ForgeError> {
        let Some(forge) = self.forge_for(host) else {
            return Err(ForgeError::NotProvided(format!("no forge handles {host}")));
        };
        if !forge.methods.iter().any(|m| m == method) {
            return Err(ForgeError::NotProvided(format!(
                "{} doesn't provide {method}",
                forge.title
            )));
        }
        let plugin = if forge.core {
            forge.id.clone()
        } else {
            forge
                .id
                .split_once('.')
                .map_or_else(|| forge.id.clone(), |(plugin, _)| plugin.to_string())
        };
        let stop = Arc::new(Stop::default());
        worker::stop_at(Instant::now() + self.limits.command, &stop);
        let (reply, answer) = tokio::sync::oneshot::channel();
        let job = Work::Forge(Box::new(ForgeJob {
            forge: forge.id.clone(),
            method: method.to_string(),
            args,
            stop,
            reply,
            review: Some(context),
        }));
        let sent = {
            let mut inner = self.inner();
            self.send(&mut inner, &plugin, job)
        };
        // Not sent: the plugin is off, or its thread couldn't start. Not its bug.
        sent.map_err(ForgeError::Failed)?;
        match answer.await.unwrap_or(Err(CheckFailure::Cancelled)) {
            Ok(value) => Ok(value),
            Err(failure) => {
                let task = format!("{}.{method}", forge.id);
                let reported = self.report_failure(&plugin, &forge.title, &task, failure);
                Err(match reported.fault {
                    Some(fault) => ForgeError::Fault(fault),
                    None => ForgeError::Failed(reported.message),
                })
            }
        }
    }

    /// Records a failed worker job against its plugin and says what went wrong. Only a Lua error
    /// (the plugin's bug) counts as a crash, and turns the plugin off when it has crashed too
    /// often; a kind it raised with `nit.error` is the plugin telling what happened.
    fn report_failure(
        &self,
        plugin: &str,
        what: &str,
        task: &str,
        failure: CheckFailure,
    ) -> Reported {
        let (level, message, crash, fault) = match failure {
            CheckFailure::Cancelled => ("info", format!("{task}: cancelled"), false, None),
            CheckFailure::TooLong => {
                let secs = self.limits.command.as_secs_f64();
                (
                    "warn",
                    format!("{what} took longer than {secs} s, so nit stopped it"),
                    false,
                    None,
                )
            }
            CheckFailure::Failed(message) => ("error", format!("{task}: {message}"), true, None),
            CheckFailure::Threw {
                kind,
                message,
                retry_after,
            } => match fault_kind(&kind) {
                None => ("info", format!("{task}: cancelled: {message}"), false, None),
                Some(k) => (
                    "warn",
                    format!("{task}: {kind}: {message}"),
                    false,
                    Some(fault(k, &message, retry_after)),
                ),
            },
        };
        let mut inner = self.inner();
        self.record(&mut inner, plugin, &Of::default(), level, &message);
        if crash && self.crashed(&mut inner, plugin) {
            let text = format!(
                "turned off: it failed {} times in a minute",
                self.limits.crashes
            );
            self.record(&mut inner, plugin, &Of::default(), "error", &text);
        }
        Reported { message, fault }
    }

    /// The specs of the bundled plugins, read the first time they are asked for.
    fn core_specs(&self) -> &HashMap<String, Spec> {
        self.core_specs.get_or_init(|| {
            let mut out = HashMap::new();
            for plugin in core::CORE {
                let Some(source) = plugin.file("plugin.lua") else {
                    continue;
                };
                match spec::read_named(plugin.name, source) {
                    Ok(mut spec) => {
                        for scanner in &mut spec.scanners {
                            scanner.core = true;
                        }
                        for forge in &mut spec.forges {
                            forge.core = true;
                        }
                        out.insert(plugin.name.to_string(), spec);
                    }
                    Err(e) => (self.print)(&format!("core plugin {}: {e}", plugin.name)),
                }
            }
            out
        })
    }

    /// Reads `name`'s spec again if its files changed, and unloads it if so.
    fn refresh(&self, inner: &mut Inner, name: &str) {
        let dir = self.dir.join(name);
        let hash = tree_stamp(&dir);
        if inner.specs.get(name).is_some_and(|r| r.hash == hash) {
            return;
        }
        if !spec::has_entry(&dir) {
            inner.specs.remove(name);
            inner.workers.remove(name);
            return;
        }
        let parsed = spec::read_installed(&dir);
        inner
            .specs
            .insert(name.to_string(), Read { hash, spec: parsed });
        inner.workers.remove(name);
    }

    /// Starts `command` for the page of `review`: the run as it begins, its changes through
    /// `publish` until it ends. Run inside nit's tokio runtime.
    ///
    /// `traceparent` (W3C) puts the run in the trace of the page's span for it: its trace id is
    /// on the run and on every line of the log the run writes. Without one, the run starts a trace.
    ///
    /// # Errors
    ///
    /// [`NoCommand`] when no plugin declares `command`.
    pub fn run(
        &self,
        command: &str,
        review: &str,
        traceparent: Option<&str>,
        publish: Publish,
    ) -> Result<PluginRun, NoCommand> {
        self.run_with_review(command, review, traceparent, publish, None)
    }

    /// Starts `command` with the review context its callback can read through `ctx.review`.
    ///
    /// # Errors
    ///
    /// [`NoCommand`] when no plugin declares `command`.
    #[allow(clippy::needless_pass_by_value)] // Kept by the run until it ends.
    pub fn run_with_review(
        &self,
        command: &str,
        review: &str,
        traceparent: Option<&str>,
        publish: Publish,
        context: Option<Arc<ReviewContext>>,
    ) -> Result<PluginRun, NoCommand> {
        let name = command.split('.').next().unwrap_or_default().to_string();
        let mut inner = self.inner();
        if spec::has_entry(&self.dir.join(&name)) {
            self.refresh(&mut inner, &name);
        }
        let title = inner
            .specs
            .get(&name)
            .and_then(|r| r.spec.as_ref().ok())
            .and_then(|s| s.commands.iter().find(|c| c.id == command))
            .map(|c| c.title.clone())
            .ok_or_else(|| NoCommand(format!("there's no plugin command \"{command}\"")))?;
        let mut run = PluginRun {
            id: nit_app::id::new_id(),
            plugin: name.clone(),
            label: label(&name),
            command: command.to_string(),
            title,
            state: PluginRunState::Running,
            started_at: now_ms(),
            trace_id: trace_of(traceparent),
            progress: None,
            fault: None,
        };
        if !self.is_on(&name) {
            return Err(NoCommand(format!(
                "{} is turned off in your settings",
                label(&name)
            )));
        }
        self.record(&mut inner, &name, &Of::run(&run), "info", "started");
        if inner.off.contains_key(&name) {
            run.state = PluginRunState::Failed;
            run.fault = Some(stopped_fault(&run.label, self.limits.crashes));
            publish(&run);
            return Ok(run);
        }

        let stop = Arc::new(Stop::default());
        worker::stop_at(Instant::now() + self.limits.command, &stop);
        let (reply, answer) = tokio::sync::oneshot::channel();
        let job = Work::Command(CommandJob {
            command: command.to_string(),
            run: run.id.clone(),
            stop: stop.clone(),
            reply,
            review: context,
        });
        if let Err(why) = self.send(&mut inner, &name, job) {
            drop(inner);
            return Ok(self.finish_now(run, &why, &publish));
        }
        inner.runs.insert(
            run.id.clone(),
            Live {
                run: run.clone(),
                review: review.to_string(),
                stop,
                publish: publish.clone(),
            },
        );
        drop(inner);
        publish(&run);

        let (me, id) = (self.me.clone(), run.id.clone());
        tokio::spawn(async move {
            let outcome = answer
                .await
                .unwrap_or_else(|_| Outcome::bug("the plugin's thread stopped"));
            if let Some(me) = me.upgrade() {
                me.finish(&id, outcome);
            }
        });
        Ok(run)
    }

    /// Hands `work` to the plugin's thread, starting it with the first.
    fn send(&self, inner: &mut Inner, name: &str, work: Work) -> Result<(), String> {
        let core = core::find(name);
        let hash = if core.is_some() {
            [0; 32]
        } else {
            inner.specs.get(name).map_or_default(|r| r.hash)
        };
        if inner.workers.get(name).is_none_or(|(h, _)| *h != hash) {
            let spec = if core.is_some() {
                self.core_specs()
                    .get(name)
                    .cloned()
                    .ok_or_else(|| "the bundled plugin's spec can't be read".to_string())?
            } else {
                inner
                    .specs
                    .get(name)
                    .and_then(|r| r.spec.as_ref().ok())
                    .cloned()
                    .ok_or_else(|| "the plugin's spec can't be read".to_string())?
            };
            let source = core.map_or_else(|| Source::Dir(self.dir.join(name)), Source::Embedded);
            let host: Arc<dyn Host> = Arc::new(Link(self.me.clone()));
            let worker = Worker::start(
                source,
                name.to_string(),
                self.limits.memory,
                host,
                spec,
                self.options_of(name),
            )
            .map_err(|e| format!("nit couldn't start the plugin: {e}"))?;
            inner.workers.insert(name.to_string(), (hash, worker));
        }
        if let Some(Ok(())) = inner.workers.get(name).map(|(_, w)| w.send(work)) {
            Ok(())
        } else {
            inner.workers.remove(name);
            Err("the plugin's thread stopped".into())
        }
    }

    /// Runs every active plugin check over `files` for the page of `review`, returning their
    /// findings. Files are filtered in Rust; a plugin gets one job per check with only the files
    /// its filters match.
    pub async fn run_checks(
        &self,
        review: &str,
        context: Arc<ReviewContext>,
        files: Vec<CheckInput>,
    ) -> Vec<CheckFinding> {
        let files = Arc::new(files);
        let active = self.active_checks();
        if files.is_empty() || active.is_empty() {
            return vec![];
        }
        let mut waiting = vec![];
        let mut stops: Vec<Arc<Stop>> = vec![];
        {
            let mut inner = self.inner();
            for check in active {
                let picked = check::matching(&check, &files);
                if picked.is_empty() {
                    continue;
                }
                let Some(plugin) = check.id.split('.').next().filter(|p| !p.is_empty()) else {
                    continue;
                };
                let plugin = plugin.to_string();
                let stop = Arc::new(Stop::default());
                worker::stop_at(Instant::now() + self.limits.command, &stop);
                let (reply, answer) = tokio::sync::oneshot::channel();
                let job = CheckJob {
                    check: check.id.clone(),
                    files: Arc::clone(&files),
                    picked,
                    stop: stop.clone(),
                    reply,
                    review: Some(Arc::clone(&context)),
                };
                match self.send(&mut inner, &plugin, Work::Check(job)) {
                    Ok(()) => {
                        inner.checks_live.push((review.to_string(), stop.clone()));
                        stops.push(stop);
                        waiting.push((check, plugin, answer));
                    }
                    Err(why) => {
                        let message = format!("{}: {why}", check.title);
                        self.record(&mut inner, &plugin, &Of::default(), "error", &message);
                    }
                }
            }
        }
        let mut findings = vec![];
        let mut failures = vec![];
        for (check, plugin, answer) in waiting {
            let outcome = answer.await.unwrap_or_default();
            findings.extend(outcome.findings);
            if let Some(failure) = outcome.failure {
                failures.push((check, plugin, failure));
            }
        }
        self.inner()
            .checks_live
            .retain(|(_, stop)| !stops.iter().any(|s| Arc::ptr_eq(s, stop)));
        for (check, plugin, failure) in failures {
            // The review closed under them: nothing to say.
            if !matches!(failure, CheckFailure::Cancelled) {
                self.report_failure(&plugin, &check.title, &check.id, failure);
            }
        }
        findings.sort_by(|a, b| {
            (&a.path, a.line, &a.check, &a.message).cmp(&(&b.path, b.line, &b.check, &b.message))
        });
        findings
    }

    /// Checks from plugins that are on, by their spec as it is now.
    fn active_checks(&self) -> Vec<Check> {
        let on: Vec<String> = self
            .list()
            .into_iter()
            .filter(|p| p.state == PluginState::On)
            .map(|p| p.name)
            .collect();
        let inner = self.inner();
        on.iter()
            .filter_map(|name| inner.specs.get(name)?.spec.as_ref().ok())
            .flat_map(|spec| spec.checks.clone())
            .collect()
    }

    fn finish_now(&self, mut run: PluginRun, why: &str, publish: &Publish) -> PluginRun {
        run.state = PluginRunState::Failed;
        run.fault = Some(PluginFault {
            kind: PluginFaultKind::Failed,
            message: why.to_string(),
            retry_at: None,
        });
        self.record(&mut self.inner(), &run.plugin, &Of::run(&run), "error", why);
        publish(&run);
        run
    }

    /// What nit shows for how a run ended, and the crash it counts.
    fn finish(&self, id: &str, outcome: Outcome) {
        let mut inner = self.inner();
        let Some(Live {
            mut run, publish, ..
        }) = inner.runs.remove(id)
        else {
            return;
        };
        let took = now_ms() - run.started_at;
        let (state, fault, line) = match outcome {
            Outcome::Done => (
                PluginRunState::Done,
                None,
                ("info", format!("done in {took} ms")),
            ),
            Outcome::Stopped(Reason::Cancelled) => (
                PluginRunState::Cancelled,
                None,
                ("info", format!("cancelled after {took} ms")),
            ),
            Outcome::Stopped(Reason::TooLong) => {
                let secs = self.limits.command.as_secs_f64();
                let message = format!("{} took longer than {secs} s, so nit stopped it", run.title);
                (
                    PluginRunState::Failed,
                    Some(fault(PluginFaultKind::TooLong, &message, None)),
                    ("warn", message),
                )
            }
            Outcome::Threw {
                kind: Some(kind),
                message,
                retry_after,
            } => match fault_kind(&kind) {
                None => (
                    PluginRunState::Cancelled,
                    None,
                    ("info", format!("cancelled: {message}")),
                ),
                Some(k) => {
                    let line = ("warn", format!("{kind}: {message}"));
                    (
                        PluginRunState::Failed,
                        Some(fault(k, &message, retry_after)),
                        line,
                    )
                }
            },
            Outcome::Threw {
                kind: None,
                message,
                ..
            } => {
                let line = ("error", message.clone());
                let fault = if self.crashed(&mut inner, &run.plugin) {
                    stopped_fault(&run.label, self.limits.crashes)
                } else {
                    fault(PluginFaultKind::Failed, &message, None)
                };
                (PluginRunState::Failed, Some(fault), line)
            }
        };
        run.state = state;
        run.fault = fault;
        run.progress = None;
        self.record(&mut inner, &run.plugin, &Of::run(&run), line.0, &line.1);
        if run
            .fault
            .as_ref()
            .is_some_and(|f| f.kind == PluginFaultKind::Stopped)
        {
            let text = format!(
                "turned off: it failed {} times in a minute",
                self.limits.crashes
            );
            self.record(&mut inner, &run.plugin, &Of::default(), "error", &text);
        }
        drop(inner);
        publish(&run);
    }

    /// Counts a crash; true when it turns the plugin off.
    fn crashed(&self, inner: &mut Inner, name: &str) -> bool {
        let now = Instant::now();
        let window = self.limits.crash_window;
        let crashes = inner.crashes.entry(name.to_string()).or_default();
        crashes.retain(|at| now.duration_since(*at) < window);
        crashes.push_back(now);
        if crashes.len() < self.limits.crashes {
            return false;
        }
        inner.off.insert(name.to_string(), now_ms());
        inner.workers.remove(name);
        true
    }

    /// Turns a plugin that crashed too often back on. False when it wasn't off.
    pub fn turn_on(&self, name: &str) -> bool {
        let mut inner = self.inner();
        inner.crashes.remove(name);
        let was_off = inner.off.remove(name).is_some();
        if was_off {
            self.record(&mut inner, name, &Of::default(), "info", "turned back on");
        }
        was_off
    }

    /// Stops every command and check `review`'s page started: it closed.
    pub fn cancel_review(&self, review: &str) {
        let inner = self.inner();
        for live in inner.runs.values().filter(|l| l.review == review) {
            live.stop.stop(Reason::Cancelled);
        }
        for (_, stop) in inner.checks_live.iter().filter(|(r, _)| r == review) {
            stop.stop(Reason::Cancelled);
        }
    }

    /// The plugin's log, oldest first; None when there's no such plugin.
    pub fn log_of(&self, name: &str) -> Option<Vec<LogLine>> {
        let inner = self.inner();
        if !inner.specs.contains_key(name) && core::find(name).is_none() {
            return None;
        }
        Some(
            inner
                .logs
                .get(name)
                .map_or_default(|l| l.iter().cloned().collect()),
        )
    }

    /// A line the plugin wrote, or an effect it had, put down against its run.
    fn log(&self, plugin: &str, run: Option<&str>, level: &str, text: &str) {
        let mut inner = self.inner();
        let of = run.and_then(|r| inner.runs.get(r)).map_or_else(
            || Of {
                run: run.map(str::to_string),
                ..Of::default()
            },
            |l| Of::run(&l.run),
        );
        self.record(&mut inner, plugin, &of, level, text);
    }

    /// `nit --debug` turns this on while it watches, and off when it leaves.
    pub fn set_debug(&self, on: bool) {
        self.debug.store(on, Ordering::SeqCst);
    }

    #[must_use]
    pub fn debugging(&self) -> bool {
        self.debug.load(Ordering::SeqCst)
    }

    /// Prints `line` for `nit --debug`, when it's watching.
    pub fn debug_line(&self, line: &str) {
        if self.debugging() {
            (self.print)(line);
        }
    }

    fn record(&self, inner: &mut Inner, plugin: &str, of: &Of, level: &str, text: &str) {
        if self.debugging() {
            let mut said = format!("plugin {plugin} {level}");
            for part in [
                &of.command,
                &of.run.as_ref().map(|r| format!("run {r}")),
                &of.trace.as_ref().map(|t| format!("trace {t}")),
            ]
            .into_iter()
            .flatten()
            {
                said.push_str(" · ");
                said.push_str(part);
            }
            (self.print)(&format!("{said} · {text}"));
        }
        push_log(inner, plugin, of, level, text);
    }
}

fn push_log(inner: &mut Inner, plugin: &str, of: &Of, level: &str, text: &str) {
    let log = inner.logs.entry(plugin.to_string()).or_default();
    if log.len() == LOG_LINES {
        log.pop_front();
    }
    log.push_back(LogLine {
        at: now_ms(),
        level: level.to_string(),
        command: of.command.clone(),
        run: of.run.clone(),
        trace: of.trace.clone(),
        text: text.to_string(),
    });
}

/// What a worker reaches nit through. Weak, so a dropped `Plugins` ends its threads.
struct Link(Weak<Plugins>);

impl Host for Link {
    fn log(&self, plugin: &str, run: Option<&str>, level: &str, text: &str) {
        if let Some(p) = self.0.upgrade() {
            p.log(plugin, run, level, text);
        }
    }

    fn open_url(&self, run: &str, url: &str) {
        let Some(p) = self.0.upgrade() else { return };
        let plugin = p.inner().runs.get(run).map(|l| l.run.plugin.clone());
        if let Some(plugin) = plugin {
            p.log(&plugin, Some(run), "info", &format!("opened {url}"));
        }
        (p.open_url)(url.to_string());
    }

    fn progress(&self, run: &str, text: Option<String>) {
        let Some(p) = self.0.upgrade() else { return };
        let mut inner = p.inner();
        let Some(live) = inner.runs.get_mut(run) else {
            return;
        };
        live.run.progress = Some(text.unwrap_or_default());
        let (now, publish) = (live.run.clone(), live.publish.clone());
        if let Some(said) = now.progress.as_deref().filter(|t| !t.is_empty()) {
            p.record(
                &mut inner,
                &now.plugin,
                &Of::run(&now),
                "info",
                &format!("progress: {said}"),
            );
        }
        drop(inner);
        publish(&now);
    }
}

/// What changed in a plugin's folder: every file's path, size and modification time.
fn tree_stamp(dir: &Path) -> [u8; 32] {
    fn add(dir: &Path, base: &Path, hasher: &mut Sha256) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            let meta = entry.metadata()?;
            let rel = path.strip_prefix(base).unwrap_or(&path);
            hasher.update(rel.to_string_lossy().as_bytes());
            hasher.update(meta.len().to_ne_bytes());
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            hasher.update(modified.to_ne_bytes());
            if meta.is_dir() {
                add(&path, base, hasher)?;
            }
        }
        Ok(())
    }
    let mut hasher = Sha256::new();
    if add(dir, dir, &mut hasher).is_err() {
        return [0; 32];
    }
    hasher.finalize().into()
}

/// The trace id in a W3C `traceparent` (`00-<trace>-<span>-<flags>`), or a new one.
fn trace_of(traceparent: Option<&str>) -> String {
    let given = traceparent.and_then(|t| t.split('-').nth(1)).filter(|id| {
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && id.bytes().any(|b| b != b'0')
    });
    given.map_or_else(
        || {
            let seed = format!("{}{}", nit_app::id::new_id(), now_ms());
            Sha256::digest(seed.as_bytes())[..16]
                .iter()
                .fold(String::new(), |mut hex, b| {
                    let _ = write!(hex, "{b:02x}");
                    hex
                })
        },
        str::to_ascii_lowercase,
    )
}

/// Whether `pattern` names `host`: an exact host, `*.host` for any subdomain, or `*` for any.
fn host_matches(pattern: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    if pattern == "*" {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    host == pattern
}

/// The plugin as a person reads it: `linear` → `Linear`.
fn label(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map_or_default(|c| c.to_uppercase().chain(chars).collect())
}

/// The kind `nit.error` takes that stops a command without a fault.
const CANCELLED: &str = "cancelled";

/// What `nit.error`'s `kind` is shown as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Raised {
    Fault(PluginFaultKind),
    /// The command stopped without a fault.
    Cancelled,
}

/// What `nit.error`'s `kind`, by its name, is shown as: one of the faults a plugin raises, or
/// [`CANCELLED`]; `None` for a name that is neither.
fn raised(kind: &str) -> Option<Raised> {
    use serde::de::{value, Deserialize, IntoDeserializer};
    if kind == CANCELLED {
        return Some(Raised::Cancelled);
    }
    let fault =
        PluginFaultKind::deserialize(IntoDeserializer::<value::Error>::into_deserializer(kind))
            .ok()?;
    raisable(fault).then_some(Raised::Fault(fault))
}

/// Whether a plugin may raise it: running too long and being turned off are nit's to say.
fn raisable(kind: PluginFaultKind) -> bool {
    use PluginFaultKind as K;
    match kind {
        K::TooLong | K::Stopped => false,
        K::SignedOut
        | K::Forbidden
        | K::NotFound
        | K::RateLimited
        | K::Offline
        | K::Unavailable
        | K::Invalid
        | K::Failed => true,
    }
}

/// A `NitError`'s kind: none for `cancelled`, which isn't a fault, and `failed` for a name nit
/// doesn't know.
fn fault_kind(kind: &str) -> Option<PluginFaultKind> {
    match raised(kind) {
        Some(Raised::Fault(fault)) => Some(fault),
        Some(Raised::Cancelled) => None,
        None => Some(PluginFaultKind::Failed),
    }
}

fn fault(kind: PluginFaultKind, message: &str, retry_after: Option<f64>) -> PluginFault {
    #[allow(clippy::cast_possible_truncation)]
    let retry_at = retry_after.map(|s| now_ms() + (s * 1000.0) as i64);
    PluginFault {
        kind,
        message: message.to_string(),
        retry_at,
    }
}

/// What [`Plugins::report_failure`] logged, and the fault the plugin raised, when it raised one.
struct Reported {
    message: String,
    fault: Option<PluginFault>,
}

/// Whether a plugin is on, by its name.
type IsOn = dyn Fn(&str) -> bool + Send + Sync;

/// A plugin's configured option values, by its name.
type OptionsOf = dyn Fn(&str) -> serde_json::Map<String, serde_json::Value> + Send + Sync;

/// The file and line a Luau error names, as `demo/hooks/open.luau:20: …` says.
fn error_location(error: &str, name: &str) -> Option<(String, u32)> {
    let marker = format!("{name}/");
    let at = error.find(&marker)?;
    let rest = &error[at..];
    let (file, after) = rest.split_once(':')?;
    let (line, _) = after.split_once(':')?;
    Some((file.strip_prefix(&marker)?.to_string(), line.parse().ok()?))
}

fn stopped_fault(label: &str, crashes: usize) -> PluginFault {
    PluginFault {
        kind: PluginFaultKind::Stopped,
        message: format!("{label} failed {crashes} times in a minute, so nit turned it off."),
        retry_at: None,
    }
}

#[cfg(test)]
mod tests;
