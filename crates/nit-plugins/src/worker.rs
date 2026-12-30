//! A plugin's own thread and VM. A Luau VM can't move between threads, so each loaded plugin gets
//! one thread with a single-threaded runtime, and its commands arrive over a channel. Commands
//! run as Lua coroutines, so one that waits doesn't hold up the next.

use mlua::{Error, Function, InterruptHandle, Lua, LuaOptions, StdLib, Table, Value, VmState};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};

use crate::check::{CheckFinding, CheckInput, FileText, Hit};
use crate::core::CorePlugin;
use crate::http::{self, Request};
use crate::process::{self, Exec};
use crate::repo::Repo;
use crate::spec::{first_line, install_registration, Spec, Style};
use crate::ReviewContext;

const PRELUDE: &str = include_str!("prelude.luau");
/// How long a stopped command may take to end once told; then it's dropped where it stands.
const GRACE: Duration = Duration::from_secs(1);

/// What a worker calls back into: the plugin's log, the opener, a run's progress.
pub(crate) trait Host: Send + Sync + 'static {
    /// `run`: the run whose command logged it; none for `print` and the plugin's own loading.
    fn log(&self, plugin: &str, run: Option<&str>, level: &str, text: &str);
    fn open_url(&self, run: &str, url: &str);
    fn progress(&self, run: &str, text: Option<String>);
}

/// How a command ended, before nit decides what to show.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Done,
    /// It threw: a `NitError` has its kind, anything else is a bug and has none.
    Threw {
        kind: Option<String>,
        message: String,
        retry_after: Option<f64>,
    },
    Stopped(Reason),
}

impl Outcome {
    /// It threw something that isn't a `NitError`: the plugin's bug, or nit's.
    pub(crate) fn bug(message: impl Into<String>) -> Self {
        Self::Threw {
            kind: None,
            message: message.into(),
            retry_after: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    Cancelled = 1,
    TooLong = 2,
}

/// Stops one command: from the watchdog, when it runs too long, or from nit, when you moved on.
/// Async calls see it at once; Lua code sees it at its next step, through the VM's interrupt.
#[derive(Default)]
pub(crate) struct Stop {
    reason: AtomicU8,
    /// It showed progress, so the time limit no longer applies.
    progressed: AtomicBool,
    notify: Notify,
    interrupt: OnceLock<InterruptHandle>,
}

impl Stop {
    pub(crate) fn stop(&self, reason: Reason) {
        if self
            .reason
            .compare_exchange(0, reason as u8, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            if let Some(h) = self.interrupt.get() {
                h.arm();
            }
            self.notify.notify_waiters();
        }
    }

    pub(crate) fn reason(&self) -> Option<Reason> {
        match self.reason.load(Ordering::SeqCst) {
            1 => Some(Reason::Cancelled),
            2 => Some(Reason::TooLong),
            _ => None,
        }
    }

    async fn stopped(&self) {
        loop {
            let mut wait = pin!(self.notify.notified());
            wait.as_mut().enable();
            if self.reason().is_some() {
                return;
            }
            wait.await;
        }
    }

    /// The VM's interrupt, so a stop reaches Lua code that never waits.
    fn reach(&self, interrupt: &InterruptHandle) {
        let _ = self.interrupt.set(interrupt.clone());
        if self.reason().is_some() {
            interrupt.arm();
        }
    }
}

/// One thread for every deadline: it sleeps until the next, so a command costs nothing until
/// it's late. Checking the clock at every Lua step instead made plugins 5.9× slower.
pub(crate) fn stop_at(at: Instant, stop: &Arc<Stop>) {
    type Due = (Instant, Weak<Stop>);
    static WATCHDOG: OnceLock<Mutex<mpsc::Sender<Due>>> = OnceLock::new();
    let tx = WATCHDOG.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(Instant, Weak<Stop>)>();
        let _ = std::thread::Builder::new()
            .name("nit plugin deadlines".into())
            .spawn(move || {
                let mut due: Vec<(Instant, Weak<Stop>)> = vec![];
                loop {
                    let now = Instant::now();
                    due.retain(|(at, stop)| {
                        if *at > now {
                            return true;
                        }
                        if let Some(stop) = stop.upgrade() {
                            if !stop.progressed.load(Ordering::SeqCst) {
                                stop.stop(Reason::TooLong);
                            }
                        }
                        false
                    });
                    let wait = due
                        .iter()
                        .map(|(at, _)| at.saturating_duration_since(now))
                        .min()
                        .unwrap_or(Duration::from_secs(3600));
                    match rx.recv_timeout(wait) {
                        Ok(item) => due.push(item),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send((at, Arc::downgrade(stop)));
    }
}

pub(crate) enum Work {
    Command(CommandJob),
    Check(CheckJob),
    ScanArgs(ScanArgsJob),
    Forge(Box<ForgeJob>),
}

pub(crate) struct CommandJob {
    pub command: String,
    pub run: String,
    pub stop: Arc<Stop>,
    pub reply: oneshot::Sender<Outcome>,
    pub review: Option<Arc<ReviewContext>>,
}

pub(crate) struct CheckJob {
    pub check: String,
    pub files: Arc<Vec<CheckInput>>,
    pub picked: Vec<usize>,
    pub stop: Arc<Stop>,
    pub reply: oneshot::Sender<CheckOutcome>,
    pub review: Option<Arc<ReviewContext>>,
}

pub(crate) struct ScanArgsJob {
    pub scan: String,
    pub stop: Arc<Stop>,
    pub reply: oneshot::Sender<Result<Vec<String>, CheckFailure>>,
    pub review: Option<Arc<ReviewContext>>,
}

pub(crate) struct ForgeJob {
    pub forge: String,
    pub method: String,
    pub args: serde_json::Value,
    pub stop: Arc<Stop>,
    pub reply: oneshot::Sender<Result<serde_json::Value, CheckFailure>>,
    pub review: Option<Arc<ReviewContext>>,
}

#[derive(Debug)]
pub(crate) enum CheckFailure {
    TooLong,
    Cancelled,
    /// A Lua error: the plugin's bug, or nit's. It counts towards turning the plugin off.
    Failed(String),
    /// The plugin said what went wrong with `nit.error`: never counted as a crash.
    Threw {
        kind: String,
        message: String,
        retry_after: Option<f64>,
    },
}

#[derive(Debug, Default)]
pub(crate) struct CheckOutcome {
    pub findings: Vec<CheckFinding>,
    pub failure: Option<CheckFailure>,
}

/// Where a plugin's Lua files come from: a folder of your own, or bundled with nit.
#[derive(Clone)]
pub(crate) enum Source {
    Dir(PathBuf),
    Embedded(&'static CorePlugin),
}

/// A loaded plugin: send it jobs. Dropping it ends its thread once its commands have ended.
pub(crate) struct Worker {
    jobs: tokio::sync::mpsc::UnboundedSender<Work>,
}

impl Worker {
    pub(crate) fn start(
        source: Source,
        name: String,
        memory: usize,
        host: Arc<dyn Host>,
        spec: Spec,
        options: serde_json::Map<String, serde_json::Value>,
    ) -> std::io::Result<Worker> {
        let (jobs, rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name(format!("nit plugin {name}"))
            .spawn(move || serve(&source, &name, memory, &host, spec, options, rx))?;
        Ok(Worker { jobs })
    }

    /// The work back when the thread has gone.
    pub(crate) fn send(&self, work: Work) -> Result<(), Work> {
        self.jobs.send(work).map_err(|e| e.0)
    }
}

/// The VM's commands and checks running now, by their Lua thread, and the stop of each. Key 0 is
/// loading.
type Calls = Rc<RefCell<HashMap<usize, Arc<Stop>>>>;
/// Each running command's review context, by its Lua thread.
type Reviews = Rc<RefCell<HashMap<usize, Arc<ReviewContext>>>>;
/// Each running check's files and findings, by its Lua thread.
type Checks = Rc<RefCell<HashMap<usize, Rc<RefCell<CheckRun>>>>>;

/// The files one check is running over and what it reported so far.
struct CheckRun {
    check: String,
    files: Arc<Vec<CheckInput>>,
    picked: Vec<usize>,
    current: Option<usize>,
    findings: Vec<CheckFinding>,
    regex: HashMap<String, regex::Regex>,
}

impl CheckRun {
    fn input(&self) -> Option<&CheckInput> {
        let index = *self.current.as_ref()?;
        let picked = self.picked.get(index)?;
        self.files.get(*picked)
    }

    fn find(&mut self, pattern: &str, all: bool, limit: usize) -> Result<Vec<Hit>, String> {
        let CheckRun {
            files,
            picked,
            current,
            regex,
            ..
        } = self;
        let input = (*current)
            .and_then(|i| picked.get(i))
            .and_then(|i| files.get(*i))
            .ok_or_else(|| "no file is being checked".to_string())?;
        FileText {
            text: &input.text,
            changed: &input.lines,
        }
        .find(pattern, all, limit, regex)
    }
}

struct Vm {
    lua: Lua,
    spec: Table,
    run: Function,
    run_check: Function,
    run_scan_args: Function,
    run_forge: Function,
    interrupt: InterruptHandle,
    calls: Calls,
    reviews: Reviews,
    checks: Checks,
}

fn serve(
    source: &Source,
    name: &str,
    memory: usize,
    host: &Arc<dyn Host>,
    spec: Spec,
    options: serde_json::Map<String, serde_json::Value>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Work>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return; // The jobs' replies drop, and nit says the plugin's thread stopped.
    };
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        let mut vm: Option<Rc<Vm>> = None;
        while let Some(work) = rx.recv().await {
            let stop = match &work {
                Work::Command(job) => job.stop.clone(),
                Work::Check(job) => job.stop.clone(),
                Work::ScanArgs(job) => job.stop.clone(),
                Work::Forge(job) => job.stop.clone(),
            };
            // Loaded with the first job, inside its time limit. One that fails to load is
            // tried again with the next: it may have been stopped, not broken.
            if vm.is_none() {
                match load(source, name, memory, host, &spec, &options, &stop) {
                    Ok(loaded) => vm = Some(Rc::new(loaded)),
                    Err(why) => {
                        match work {
                            Work::Command(job) => {
                                let outcome = match job.stop.reason() {
                                    Some(reason) => Outcome::Stopped(reason),
                                    None => Outcome::bug(why),
                                };
                                let _ = job.reply.send(outcome);
                            }
                            Work::Check(job) => {
                                let failure = match job.stop.reason() {
                                    Some(Reason::TooLong) => CheckFailure::TooLong,
                                    Some(Reason::Cancelled) => CheckFailure::Cancelled,
                                    None => CheckFailure::Failed(why),
                                };
                                let _ = job.reply.send(CheckOutcome {
                                    findings: vec![],
                                    failure: Some(failure),
                                });
                            }
                            Work::ScanArgs(job) => {
                                let failure = match job.stop.reason() {
                                    Some(Reason::TooLong) => CheckFailure::TooLong,
                                    Some(Reason::Cancelled) => CheckFailure::Cancelled,
                                    None => CheckFailure::Failed(why),
                                };
                                let _ = job.reply.send(Err(failure));
                            }
                            Work::Forge(job) => {
                                let failure = match job.stop.reason() {
                                    Some(Reason::TooLong) => CheckFailure::TooLong,
                                    Some(Reason::Cancelled) => CheckFailure::Cancelled,
                                    None => CheckFailure::Failed(why),
                                };
                                let _ = job.reply.send(Err(failure));
                            }
                        }
                        continue;
                    }
                }
            }
            if let Some(vm) = &vm {
                match work {
                    Work::Command(job) => {
                        tokio::task::spawn_local(run(vm.clone(), job));
                    }
                    Work::Check(job) => {
                        tokio::task::spawn_local(run_check(vm.clone(), job));
                    }
                    Work::ScanArgs(job) => {
                        tokio::task::spawn_local(run_scan_args(vm.clone(), job));
                    }
                    Work::Forge(job) => {
                        tokio::task::spawn_local(run_forge(vm.clone(), *job));
                    }
                }
            }
        }
    });
}

fn load(
    source: &Source,
    name: &str,
    memory: usize,
    host: &Arc<dyn Host>,
    spec: &Spec,
    options: &serde_json::Map<String, serde_json::Value>,
    first: &Arc<Stop>,
) -> Result<Vm, String> {
    let calls: Calls = Rc::default();
    let reviews: Reviews = Rc::default();
    let checks: Checks = Rc::default();
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::new()).map_err(|e| e.to_string())?;
    let interrupt = lua.set_interrupt_oneshot({
        let calls = calls.clone();
        move |lua| interrupted(lua, &calls)
    });
    calls.borrow_mut().insert(0, first.clone());
    first.reach(&interrupt);
    let vm = (|| -> mlua::Result<Vm> {
        lua.set_memory_limit(memory)?;
        install_require(&lua, source, name)?;
        let raw = raw(
            &lua,
            name,
            host,
            &calls,
            &reviews,
            &checks,
            &spec.permissions,
        )?;
        let api: Table = lua.load(PRELUDE).set_name("=prelude").call(raw)?;
        lua.sandbox(true)?;
        let entries = match source {
            Source::Dir(dir) => std::fs::read_to_string(dir.join("plugin.lua")),
            Source::Embedded(core) => core
                .file("plugin.lua")
                .map(str::to_string)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no plugin.lua")),
        }
        .map_err(|e| Error::runtime(format!("{name}/plugin.lua can't be read: {e}")))?;
        let spec = match spec.style {
            Style::Legacy => lua
                .load(entries)
                .set_name(format!("@{name}/plugin.lua"))
                .eval()?,
            Style::Registered => {
                let prelude_nit: Table = lua.globals().get("nit")?;
                let (nit, registry) = install_registration(&lua)?;
                if let Ok(error) = prelude_nit.get::<Function>("error") {
                    nit.set("error", error)?;
                }
                install_options(&lua, &nit, &registry, options)?;
                lua.globals().set("nit", nit)?;
                let _: Value = lua
                    .load(entries)
                    .set_name(format!("@{name}/plugin.lua"))
                    .eval()?;
                registered_spec_table(&lua, &registry, name)?
            }
        };
        Ok(Vm {
            run: api.get("run")?,
            run_check: api.get("check")?,
            run_scan_args: api.get("scan_args")?,
            run_forge: api.get("forge_call")?,
            spec,
            lua: lua.clone(),
            interrupt: interrupt.clone(),
            calls: calls.clone(),
            reviews,
            checks,
        })
    })()
    .map_err(|e| first_line(&e.to_string()));
    calls.borrow_mut().remove(&0);
    vm
}

/// Replaces `nit.options` in a worker so declared defaults are merged with the plugin's saved
/// option values before callbacks use the returned table.
fn install_options(
    lua: &Lua,
    nit: &Table,
    registry: &Table,
    configured: &serde_json::Map<String, serde_json::Value>,
) -> mlua::Result<()> {
    let registry = registry.clone();
    let configured = configured.clone();
    let options = lua.create_function(move |lua, defaults: Table| {
        let out = lua.create_table()?;
        for pair in defaults.pairs::<Value, Value>() {
            let (key, default) = pair?;
            let Value::String(name) = &key else {
                return Err(Error::runtime("nit.options keys must be strings"));
            };
            let name = name.to_str()?.to_owned();
            let value = match configured.get(&name) {
                Some(value) => json_to_lua(lua, value)?,
                None => default,
            };
            out.set(key, value)?;
        }
        registry.set("options", out.clone())?;
        Ok(out)
    })?;
    nit.set("options", options)
}

fn json_to_lua(lua: &Lua, value: &serde_json::Value) -> mlua::Result<Value> {
    Ok(match value {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(v) => Value::Boolean(*v),
        serde_json::Value::Number(n) => n.as_i64().map_or_else(
            || Value::Number(n.as_f64().unwrap_or_default()),
            Value::Integer,
        ),
        serde_json::Value::String(s) => Value::String(lua.create_string(s)?),
        serde_json::Value::Array(items) => {
            let table = lua.create_table()?;
            for (i, item) in items.iter().enumerate() {
                table.set(i + 1, json_to_lua(lua, item)?)?;
            }
            Value::Table(table)
        }
        serde_json::Value::Object(map) => {
            let table = lua.create_table()?;
            for (key, item) in map {
                table.set(key.as_str(), json_to_lua(lua, item)?)?;
            }
            Value::Table(table)
        }
    })
}

/// The table the prelude reads for a registered plugin: one command per `nit.command`, one check
/// per `nit.check`, and the options its `nit.options` returned.
fn registered_spec_table(lua: &Lua, registry: &Table, name: &str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (field, target) in [("commands", "commands"), ("checks", "checks")] {
        let list = lua.create_table()?;
        let registered: Table = registry.get(field)?;
        for (i, entry) in registered.sequence_values::<Table>().enumerate() {
            let entry = entry?;
            let raw: String = entry.get("id")?;
            let run: Function = entry.get("run")?;
            let id = crate::spec::contribution_id(name, &raw).map_err(Error::runtime)?;
            let c = lua.create_table()?;
            c.set("id", id)?;
            c.set("run", run)?;
            list.set(i + 1, c)?;
        }
        table.set(target, list)?;
    }
    table.set("scanners", registered_scanners(lua, registry, name)?)?;
    table.set("forges", registered_forges(lua, registry, name)?)?;
    if let Value::Table(options) = registry.get::<Value>("options")? {
        let list = lua.create_table()?;
        for (i, pair) in options.pairs::<Value, Value>().enumerate() {
            let (key, value) = pair?;
            let Value::String(key) = key else {
                continue;
            };
            let kind = match &value {
                Value::Boolean(_) => "boolean",
                Value::Integer(_) | Value::Number(_) => "number",
                Value::Table(_) => "table",
                _ => "string",
            };
            let entry = lua.create_table()?;
            entry.set("key", key.to_str()?.to_owned())?;
            entry.set("type", kind)?;
            entry.set("default", value)?;
            list.set(i + 1, entry)?;
        }
        table.set("options", list)?;
    }
    Ok(table)
}

/// The scanner argument functions a worker needs by id: only scanners whose `args` is a function.
fn registered_scanners(lua: &Lua, registry: &Table, name: &str) -> mlua::Result<Table> {
    let list = lua.create_table()?;
    let registered: Table = registry.get("scanners")?;
    for (i, entry) in registered.sequence_values::<Table>().enumerate() {
        let entry = entry?;
        let opts: Table = entry.get("opts")?;
        let args: Value = opts.get("args")?;
        if !matches!(args, Value::Function(_)) {
            continue;
        }
        let raw: String = entry.get("id")?;
        let id = crate::spec::scanner_id(name, &raw).map_err(Error::runtime)?;
        let c = lua.create_table()?;
        c.set("id", id)?;
        c.set("args", args)?;
        list.set(i + 1, c)?;
    }
    Ok(list)
}

/// The forge callback functions a worker needs by id.
fn registered_forges(lua: &Lua, registry: &Table, name: &str) -> mlua::Result<Table> {
    let list = lua.create_table()?;
    let registered: Table = registry.get("forges")?;
    for (i, entry) in registered.sequence_values::<Table>().enumerate() {
        let entry = entry?;
        let raw: String = entry.get("id")?;
        let methods: Table = entry.get("callbacks")?;
        let id = crate::spec::forge_id(name, &raw).map_err(Error::runtime)?;
        let c = lua.create_table()?;
        c.set("id", id)?;
        c.set("methods", methods)?;
        list.set(i + 1, c)?;
    }
    Ok(list)
}

/// Runs when the interrupt is armed: a stopped command's Lua code errors at its next step. While
/// any is stopped it stays armed, so a plugin that catches the error with pcall is stopped again.
fn interrupted(lua: &Lua, calls: &Calls) -> mlua::Result<VmState> {
    let calls = calls.borrow();
    if !calls.values().any(|s| s.reason().is_some()) {
        return Ok(VmState::Continue);
    }
    if let Some(h) = calls.values().find_map(|s| s.interrupt.get()) {
        h.arm();
    }
    let me = lua.current_thread().to_pointer() as usize;
    match calls.get(&me) {
        Some(stop) if stop.reason().is_none() => Ok(VmState::Continue),
        // Its own call stopped, or code with no call of its own (loading, a coroutine it made).
        _ => Err(Error::runtime("stopped by nit")),
    }
}

async fn run(vm: Rc<Vm>, job: CommandJob) {
    let outcome = match vm.lua.create_thread(vm.run.clone()) {
        Ok(thread) => {
            let key = thread.to_pointer() as usize;
            vm.calls.borrow_mut().insert(key, job.stop.clone());
            if let Some(review) = job.review.clone() {
                vm.reviews.borrow_mut().insert(key, review);
            }
            job.stop.reach(&vm.interrupt);
            let answer = match thread.into_async::<Table>((
                vm.spec.clone(),
                job.command.as_str(),
                job.run.as_str(),
            )) {
                Ok(call) => drive(&job.stop, call).await,
                Err(e) => Some(Err(e)),
            };
            vm.calls.borrow_mut().remove(&key);
            vm.reviews.borrow_mut().remove(&key);
            match (job.stop.reason(), answer) {
                (Some(reason), _) => Outcome::Stopped(reason),
                (None, Some(Ok(t))) => outcome(&t),
                (None, Some(Err(e))) => Outcome::bug(first_line(&e.to_string())),
                (None, None) => Outcome::Stopped(Reason::Cancelled),
            }
        }
        Err(e) => Outcome::bug(e.to_string()),
    };
    let _ = job.reply.send(outcome);
}

async fn run_check(vm: Rc<Vm>, job: CheckJob) {
    let state = Rc::new(RefCell::new(CheckRun {
        check: job.check.clone(),
        files: job.files,
        picked: job.picked,
        current: None,
        findings: vec![],
        regex: HashMap::new(),
    }));
    let outcome = match vm.lua.create_thread(vm.run_check.clone()) {
        Ok(thread) => {
            let key = thread.to_pointer() as usize;
            vm.calls.borrow_mut().insert(key, job.stop.clone());
            if let Some(review) = job.review.clone() {
                vm.reviews.borrow_mut().insert(key, review);
            }
            vm.checks.borrow_mut().insert(key, state.clone());
            job.stop.reach(&vm.interrupt);
            let answer = match thread.into_async::<Table>((vm.spec.clone(), job.check.as_str())) {
                Ok(call) => drive(&job.stop, call).await,
                Err(e) => Some(Err(e)),
            };
            vm.calls.borrow_mut().remove(&key);
            vm.reviews.borrow_mut().remove(&key);
            vm.checks.borrow_mut().remove(&key);
            match (job.stop.reason(), answer) {
                (Some(Reason::TooLong), _) => CheckOutcome {
                    findings: vec![],
                    failure: Some(CheckFailure::TooLong),
                },
                (Some(Reason::Cancelled), _) | (None, None) => CheckOutcome {
                    findings: vec![],
                    failure: Some(CheckFailure::Cancelled),
                },
                (None, Some(Ok(t))) => {
                    if t.get::<bool>("ok").unwrap_or(false) {
                        CheckOutcome {
                            findings: state.borrow().findings.clone(),
                            failure: None,
                        }
                    } else {
                        CheckOutcome {
                            findings: vec![],
                            failure: Some(failure(&t)),
                        }
                    }
                }
                (None, Some(Err(e))) => CheckOutcome {
                    findings: vec![],
                    failure: Some(CheckFailure::Failed(first_line(&e.to_string()))),
                },
            }
        }
        Err(e) => CheckOutcome {
            findings: vec![],
            failure: Some(CheckFailure::Failed(e.to_string())),
        },
    };
    let _ = job.reply.send(outcome);
}

async fn run_scan_args(vm: Rc<Vm>, job: ScanArgsJob) {
    let outcome = match vm.lua.create_thread(vm.run_scan_args.clone()) {
        Ok(thread) => {
            let key = thread.to_pointer() as usize;
            vm.calls.borrow_mut().insert(key, job.stop.clone());
            if let Some(review) = job.review.clone() {
                vm.reviews.borrow_mut().insert(key, review);
            }
            job.stop.reach(&vm.interrupt);
            let answer = match thread.into_async::<Table>((vm.spec.clone(), job.scan.as_str())) {
                Ok(call) => drive(&job.stop, call).await,
                Err(e) => Some(Err(e)),
            };
            vm.calls.borrow_mut().remove(&key);
            vm.reviews.borrow_mut().remove(&key);
            match (job.stop.reason(), answer) {
                (Some(Reason::TooLong), _) => Err(CheckFailure::TooLong),
                (Some(Reason::Cancelled), _) | (None, None) => Err(CheckFailure::Cancelled),
                (None, Some(Ok(t))) => {
                    if t.get::<bool>("ok").unwrap_or(false) {
                        let args = t
                            .get::<Option<Table>>("args")
                            .ok()
                            .flatten()
                            .map_or_default(|list| {
                                list.sequence_values::<String>().flatten().collect()
                            });
                        Ok(args)
                    } else {
                        Err(failure(&t))
                    }
                }
                (None, Some(Err(e))) => Err(CheckFailure::Failed(first_line(&e.to_string()))),
            }
        }
        Err(e) => Err(CheckFailure::Failed(e.to_string())),
    };
    let _ = job.reply.send(outcome);
}

async fn run_forge(vm: Rc<Vm>, job: ForgeJob) {
    let args = match json_to_lua(&vm.lua, &job.args) {
        Ok(args) => args,
        Err(e) => {
            let _ = job.reply.send(Err(CheckFailure::Failed(e.to_string())));
            return;
        }
    };
    let outcome = match vm.lua.create_thread(vm.run_forge.clone()) {
        Ok(thread) => {
            let key = thread.to_pointer() as usize;
            vm.calls.borrow_mut().insert(key, job.stop.clone());
            if let Some(review) = job.review.clone() {
                vm.reviews.borrow_mut().insert(key, review);
            }
            job.stop.reach(&vm.interrupt);
            let answer = match thread.into_async::<Table>((
                vm.spec.clone(),
                job.forge.as_str(),
                job.method.as_str(),
                args,
            )) {
                Ok(call) => drive(&job.stop, call).await,
                Err(e) => Some(Err(e)),
            };
            vm.calls.borrow_mut().remove(&key);
            vm.reviews.borrow_mut().remove(&key);
            match (job.stop.reason(), answer) {
                (Some(Reason::TooLong), _) => Err(CheckFailure::TooLong),
                (Some(Reason::Cancelled), _) | (None, None) => Err(CheckFailure::Cancelled),
                (None, Some(Ok(t))) => {
                    if t.get::<bool>("ok").unwrap_or(false) {
                        let value = t.get::<Value>("result").unwrap_or(Value::Nil);
                        lua_to_json(&value).map_err(CheckFailure::Failed)
                    } else {
                        Err(failure(&t))
                    }
                }
                (None, Some(Err(e))) => Err(CheckFailure::Failed(first_line(&e.to_string()))),
            }
        }
        Err(e) => Err(CheckFailure::Failed(e.to_string())),
    };
    let _ = job.reply.send(outcome);
}

fn lua_to_json(value: &Value) -> Result<serde_json::Value, String> {
    Ok(match value {
        Value::Nil => serde_json::Value::Null,
        Value::Boolean(b) => serde_json::Value::Bool(*b),
        Value::Integer(i) => serde_json::Value::Number((*i).into()),
        Value::Number(n) => serde_json::Number::from_f64(*n)
            .map(serde_json::Value::Number)
            .ok_or_else(|| "a forge method returned a number that isn't finite".to_string())?,
        Value::String(s) => serde_json::Value::String(s.to_string_lossy()),
        Value::Table(t) => table_to_json(t)?,
        other => {
            return Err(format!(
                "a forge method can't return a {}",
                other.type_name()
            ))
        }
    })
}

fn table_to_json(t: &Table) -> Result<serde_json::Value, String> {
    let pairs: Vec<(Value, Value)> = t.clone().pairs::<Value, Value>().flatten().collect();
    let len = t.raw_len();
    let is_array = !pairs.is_empty()
        && pairs.len() == len
        && pairs.iter().all(|(key, _)| {
            matches!(key, Value::Integer(i) if *i >= 1 && usize::try_from(*i).is_ok_and(|i| i <= len))
        });
    if is_array {
        let mut out = vec![serde_json::Value::Null; len];
        for (key, value) in pairs {
            let Value::Integer(i) = key else {
                continue;
            };
            if let Ok(i) = usize::try_from(i) {
                if i >= 1 && i <= out.len() {
                    out[i - 1] = lua_to_json(&value)?;
                }
            }
        }
        return Ok(serde_json::Value::Array(out));
    }
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        let key = match key {
            Value::String(s) => s.to_string_lossy(),
            Value::Integer(i) => i.to_string(),
            _ => return Err("a forge method's table keys must be text or numbers".into()),
        };
        map.insert(key, lua_to_json(&value)?);
    }
    Ok(serde_json::Value::Object(map))
}

/// Drives a command to its end. Once it's stopped it gets a second to end; code that ignores the
/// stop is dropped where it stands.
async fn drive<F: std::future::Future>(stop: &Stop, call: F) -> Option<F::Output> {
    let mut call = pin!(call);
    tokio::select! {
        out = &mut call => Some(out),
        () = stop.stopped() => tokio::time::timeout(GRACE, &mut call).await.ok(),
    }
}

/// A check's, scanner's or forge method's `{ ok = false }`, by what it threw.
fn failure(t: &Table) -> CheckFailure {
    match outcome(t) {
        Outcome::Threw {
            kind: Some(kind),
            message,
            retry_after,
        } => CheckFailure::Threw {
            kind,
            message,
            retry_after,
        },
        Outcome::Threw { message, .. } => CheckFailure::Failed(message),
        Outcome::Done | Outcome::Stopped(_) => CheckFailure::Failed(String::new()),
    }
}

fn outcome(t: &Table) -> Outcome {
    if t.get::<bool>("ok").unwrap_or(false) {
        return Outcome::Done;
    }
    Outcome::Threw {
        kind: t.get::<Option<String>>("kind").ok().flatten(),
        message: t
            .get::<Option<String>>("message")
            .ok()
            .flatten()
            .map_or_default(|m| first_line(&m)),
        retry_after: t
            .get::<Option<f64>>("retry_after")
            .ok()
            .flatten()
            .filter(|s| s.is_finite() && *s >= 0.0),
    }
}

/// The Rust functions the prelude builds the context from.
fn raw(
    lua: &Lua,
    name: &str,
    host: &Arc<dyn Host>,
    calls: &Calls,
    reviews: &Reviews,
    checks: &Checks,
    permissions: &[String],
) -> mlua::Result<Table> {
    let raw = lua.create_table()?;
    raw.set("plugin", name)?;
    check_raw(lua, &raw, checks)?;
    repo_raw(lua, &raw, reviews)?;
    review_raw(lua, &raw, reviews)?;
    exec_raw(
        lua,
        &raw,
        reviews,
        permissions.iter().any(|p| p == "process"),
    )?;
    http_raw(lua, &raw, permissions.iter().any(|p| p == "http"))?;
    json_raw(lua, &raw)?;
    raw.set(
        "known_kind",
        lua.create_function(|_, kind: mlua::Value| {
            let known = match kind {
                mlua::Value::String(kind) => kind
                    .to_str()
                    .is_ok_and(|kind| super::raised(&kind).is_some()),
                _ => false,
            };
            Ok(known)
        })?,
    )?;
    let (h, plugin) = (host.clone(), name.to_string());
    raw.set(
        "log",
        lua.create_function(
            move |_, (run, level, text): (Option<String>, String, String)| {
                h.log(&plugin, run.as_deref(), &level, &text);
                Ok(())
            },
        )?,
    )?;
    let h = host.clone();
    raw.set(
        "open_url",
        lua.create_function(move |_, (run, url): (String, String)| {
            let lower = url.to_ascii_lowercase();
            let web = (lower.starts_with("https://") || lower.starts_with("http://"))
                && !url.chars().any(char::is_whitespace);
            if !web {
                return Ok(Some(format!(
                    "ctx:open_url opens web addresses only, not \"{url}\""
                )));
            }
            h.open_url(&run, &url);
            Ok(None)
        })?,
    )?;
    let c = calls.clone();
    raw.set(
        "sleep",
        lua.create_async_function(move |lua, seconds: f64| {
            let stop = c
                .borrow()
                .get(&(lua.current_thread().to_pointer() as usize))
                .cloned();
            async move {
                let wait = Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::MAX);
                let Some(stop) = stop else {
                    tokio::time::sleep(wait).await;
                    return Ok(());
                };
                tokio::select! {
                    () = tokio::time::sleep(wait) => Ok(()),
                    () = stop.stopped() => Err(Error::runtime("stopped by nit")),
                }
            }
        })?,
    )?;
    let (h, c) = (host.clone(), calls.clone());
    // `ctx:progress` takes a fraction done, which the page doesn't show yet: only its text is kept.
    raw.set(
        "progress",
        lua.create_function(
            move |lua, (run, _fraction, text): (String, Option<f64>, Option<String>)| {
                if let Some(stop) = c
                    .borrow()
                    .get(&(lua.current_thread().to_pointer() as usize))
                {
                    stop.progressed.store(true, Ordering::SeqCst);
                }
                h.progress(&run, text);
                Ok(())
            },
        )?,
    )?;
    Ok(raw)
}

/// The Rust functions a check callback reads its file through.
fn check_raw(lua: &Lua, raw: &Table, checks: &Checks) -> mlua::Result<()> {
    let c = checks.clone();
    raw.set(
        "check_count",
        lua.create_function(move |lua, ()| {
            let run = check_run(lua, &c)?;
            let count = run.borrow().picked.len();
            Ok(i64::try_from(count).unwrap_or(i64::MAX))
        })?,
    )?;
    let c = checks.clone();
    raw.set(
        "check_file",
        lua.create_function(move |lua, index: usize| {
            let run = check_run(lua, &c)?;
            let mut run = run.borrow_mut();
            let zero = index
                .checked_sub(1)
                .filter(|i| *i < run.picked.len())
                .ok_or_else(|| Error::runtime(format!("there's no file {index} in this check")))?;
            run.current = Some(zero);
            let picked = run.picked[zero];
            let Some(file) = run.files.get(picked) else {
                return Err(Error::runtime(format!(
                    "there's no file {index} in this check"
                )));
            };
            let table = lua.create_table()?;
            table.set("path", file.path.clone())?;
            let lines = lua.create_table()?;
            for (i, line) in file.lines.iter().enumerate() {
                lines.set(i + 1, *line)?;
            }
            table.set("lines", lines)?;
            Ok(table)
        })?,
    )?;
    search_raw(lua, raw, checks)?;
    let c = checks.clone();
    raw.set(
        "check_line",
        lua.create_function(move |lua, line: i64| {
            let Ok(line) = u32::try_from(line) else {
                return Ok(None);
            };
            if line == 0 {
                return Ok(None);
            }
            let run = check_run(lua, &c)?;
            let run = run.borrow();
            Ok(run.input().and_then(|file| {
                FileText {
                    text: &file.text,
                    changed: &file.lines,
                }
                .line(line)
                .map(str::to_string)
            }))
        })?,
    )?;
    let c = checks.clone();
    raw.set(
        "check_text",
        lua.create_function(move |lua, ()| {
            let run = check_run(lua, &c)?;
            let text = run
                .borrow()
                .input()
                .map_or_default(|file| file.text.clone());
            Ok(text)
        })?,
    )?;
    Ok(())
}

/// The search and report functions a check callback calls on its current file.
fn search_raw(lua: &Lua, raw: &Table, checks: &Checks) -> mlua::Result<()> {
    let c = checks.clone();
    raw.set(
        "check_find",
        lua.create_function(move |lua, (pattern, opts): (String, Option<Table>)| {
            let all = opts
                .as_ref()
                .and_then(|t| t.get::<Option<bool>>("all").ok().flatten())
                .unwrap_or(false);
            let limit = opts
                .as_ref()
                .and_then(|t| t.get::<Option<u32>>("limit").ok().flatten())
                .map_or(500, |l| usize::try_from(l).unwrap_or(500));
            let hits = check_run(lua, &c)?
                .borrow_mut()
                .find(&pattern, all, limit)
                .map_err(Error::runtime)?;
            let out = lua.create_table()?;
            for (i, hit) in hits.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("line", hit.line)?;
                entry.set("text", hit.text)?;
                out.set(i + 1, entry)?;
            }
            Ok(out)
        })?,
    )?;
    let c = checks.clone();
    raw.set(
        "check_report",
        lua.create_function(move |lua, (line, message): (i64, String)| {
            let Ok(line) = u32::try_from(line) else {
                return Err(Error::runtime("ctx:report needs a line of 1 or more"));
            };
            if line == 0 {
                return Err(Error::runtime("ctx:report needs a line of 1 or more"));
            }
            let run = check_run(lua, &c)?;
            let mut run = run.borrow_mut();
            let path = run
                .input()
                .map(|file| file.path.clone())
                .ok_or_else(|| Error::runtime("ctx:report is only for a file being checked"))?;
            let check = run.check.clone();
            run.findings.push(CheckFinding {
                check,
                path,
                line,
                message,
            });
            Ok(())
        })?,
    )?;
    Ok(())
}

/// The check run of the Lua thread `lua` is on.
fn check_run(lua: &Lua, checks: &Checks) -> mlua::Result<Rc<RefCell<CheckRun>>> {
    let key = lua.current_thread().to_pointer() as usize;
    checks
        .borrow()
        .get(&key)
        .cloned()
        .ok_or_else(|| Error::runtime("check functions are only available inside a check callback"))
}

/// The process function a command calls as `ctx:exec`, when its spec asks for `process`.
fn exec_raw(lua: &Lua, raw: &Table, reviews: &Reviews, allowed: bool) -> mlua::Result<()> {
    let r = reviews.clone();
    raw.set(
        "exec",
        lua.create_async_function(
            move |lua, (program, args, opts): (String, Option<Vec<String>>, Option<Table>)| {
                let root = review_of(&lua, &r).map(|context| context.repo.clone());
                let cwd = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<String>>("cwd").ok().flatten());
                let env = opts
                    .as_ref()
                    .and_then(|t| {
                        t.get::<Option<Table>>("env")
                            .ok()
                            .flatten()
                            .map(|t| t.pairs::<String, String>().flatten().collect())
                    })
                    .unwrap_or_default();
                let timeout = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<f64>>("timeout").ok().flatten())
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .and_then(|s| Duration::try_from_secs_f64(s).ok())
                    .unwrap_or(process::DEFAULT_TIMEOUT);
                async move {
                    if !allowed {
                        return Err(Error::runtime(
                            "ctx:exec needs the \"process\" permission: add permissions = { \"process\" } to nit.plugin",
                        ));
                    }
                    let Some(root) = root else {
                        return Err(Error::runtime("ctx:exec needs a review open"));
                    };
                    let out = process::run(
                        &root,
                        Exec {
                            program,
                            args: args.unwrap_or_default(),
                            cwd,
                            env,
                            timeout,
                        },
                    )
                    .await;
                    Ok((out.code, out.stdout, out.stderr, out.error))
                }
            },
        )?,
    )?;
    Ok(())
}

/// The HTTP function a command calls as `ctx:http`, when its spec asks for `http`.
fn http_raw(lua: &Lua, raw: &Table, allowed: bool) -> mlua::Result<()> {
    raw.set(
        "http",
        lua.create_async_function(
            move |lua, (url, opts): (String, Option<Table>)| {
                let method = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<String>>("method").ok().flatten())
                    .unwrap_or_else(|| "GET".to_string());
                let headers = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<Table>>("headers").ok().flatten())
                    .map_or_default(|t| t.pairs::<String, String>().flatten().collect());
                let body = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<String>>("body").ok().flatten());
                let timeout = opts
                    .as_ref()
                    .and_then(|t| t.get::<Option<f64>>("timeout").ok().flatten())
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .and_then(|s| Duration::try_from_secs_f64(s).ok())
                    .unwrap_or(http::DEFAULT_TIMEOUT);
                let lua = lua.clone();
                async move {
                    if !allowed {
                        return Err(Error::runtime(
                            "ctx:http needs the \"http\" permission: add permissions = { \"http\" } to nit.plugin",
                        ));
                    }
                    let out = http::send(Request {
                        method,
                        url,
                        headers,
                        body,
                        timeout,
                    })
                    .await;
                    let table = lua.create_table()?;
                    table.set("ok", out.ok)?;
                    table.set("status", out.status)?;
                    let headers = lua.create_table()?;
                    for (name, value) in out.headers {
                        headers.set(name, value)?;
                    }
                    table.set("headers", headers)?;
                    table.set("body", out.body)?;
                    table.set("error", out.error)?;
                    Ok(table)
                }
            },
        )?,
    )?;
    Ok(())
}

/// JSON encoding and decoding for plugins that call APIs.
fn json_raw(lua: &Lua, raw: &Table) -> mlua::Result<()> {
    raw.set(
        "json_encode",
        lua.create_function(|_, value: Value| {
            let json = lua_to_json(&value).map_err(Error::runtime)?;
            serde_json::to_string(&json)
                .map_err(|e| Error::runtime(format!("couldn't encode JSON: {e}")))
        })?,
    )?;
    raw.set(
        "json_decode",
        lua.create_function(|lua, text: String| {
            let json: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| Error::runtime(format!("invalid JSON: {e}")))?;
            json_to_lua(lua, &json)
        })?,
    )?;
    Ok(())
}

/// The review table a command or check reads as `ctx.review`.
fn review_raw(lua: &Lua, raw: &Table, reviews: &Reviews) -> mlua::Result<()> {
    let reviews = reviews.clone();
    raw.set(
        "review",
        lua.create_function(move |lua, ()| {
            let key = lua.current_thread().to_pointer() as usize;
            let Some(context) = reviews.borrow().get(&key).cloned() else {
                return Ok(Value::Nil);
            };
            let table = lua.create_table()?;
            table.set("repo", context.repo.clone())?;
            table.set("branch", context.branch.clone())?;
            table.set("base", context.base.clone())?;
            table.set("merge_base", context.merge_base.clone())?;
            let files = lua.create_table()?;
            for (i, path) in context.files.iter().enumerate() {
                files.set(i + 1, path.clone())?;
            }
            table.set("files", files)?;
            Ok(Value::Table(table))
        })?,
    )?;
    Ok(())
}

/// The repo functions a command or check calls: reading a file, listing tracked files, searching.
fn repo_raw(lua: &Lua, raw: &Table, reviews: &Reviews) -> mlua::Result<()> {
    let r = reviews.clone();
    raw.set(
        "repo_read",
        lua.create_function(move |lua, path: String| {
            let Some(context) = review_of(lua, &r) else {
                return Ok((None, Some("there's no review open".to_string())));
            };
            let repo = match Repo::new(&context.repo) {
                Ok(repo) => repo,
                Err(e) => return Ok((None, Some(e))),
            };
            match repo.read(&path) {
                Ok(text) => Ok((Some(text), None)),
                Err(e) => Ok((None, Some(e))),
            }
        })?,
    )?;
    let r = reviews.clone();
    raw.set(
        "repo_files",
        lua.create_function(move |lua, prefix: Option<String>| {
            let Some(context) = review_of(lua, &r) else {
                return Err(Error::runtime("there's no review open"));
            };
            let repo = Repo::new(&context.repo).map_err(Error::runtime)?;
            let files = repo.files().map_err(Error::runtime)?;
            let table = lua.create_table()?;
            let mut i = 0;
            for path in files {
                if prefix.as_ref().is_some_and(|p| !path.starts_with(p)) {
                    continue;
                }
                i += 1;
                table.set(i, path)?;
            }
            Ok(table)
        })?,
    )?;
    let r = reviews.clone();
    raw.set(
        "repo_remote",
        lua.create_function(move |lua, ()| {
            let Some(context) = review_of(lua, &r) else {
                return Ok(Value::Nil);
            };
            let Some(remote) = crate::repo::remote(&context.repo) else {
                return Ok(Value::Nil);
            };
            let table = lua.create_table()?;
            table.set("web", remote.web())?;
            table.set("host", remote.host)?;
            table.set("owner", remote.owner)?;
            table.set("name", remote.name)?;
            table.set("url", remote.url)?;
            Ok(Value::Table(table))
        })?,
    )?;
    let r = reviews.clone();
    raw.set(
        "repo_search",
        lua.create_function(move |lua, (pattern, opts): (String, Option<Table>)| {
            let Some(context) = review_of(lua, &r) else {
                return Err(Error::runtime("there's no review open"));
            };
            let repo = Repo::new(&context.repo).map_err(Error::runtime)?;
            let list = |key: &str| -> Vec<String> {
                match opts.as_ref().map(|t| t.get::<Value>(key)) {
                    Some(Ok(Value::String(s))) => vec![s.to_string_lossy()],
                    Some(Ok(Value::Table(t))) => t.sequence_values::<String>().flatten().collect(),
                    _ => vec![],
                }
            };
            let limit = opts
                .as_ref()
                .and_then(|t| t.get::<Option<u32>>("limit").ok().flatten())
                .map_or(200, |l| usize::try_from(l.clamp(1, 5000)).unwrap_or(200));
            let hits = repo
                .search(&pattern, &list("paths"), &list("languages"), limit)
                .map_err(Error::runtime)?;
            let out = lua.create_table()?;
            for (i, hit) in hits.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("path", hit.path)?;
                entry.set("line", hit.line)?;
                entry.set("text", hit.text)?;
                out.set(i + 1, entry)?;
            }
            Ok(out)
        })?,
    )?;
    Ok(())
}

/// The review context of the Lua thread `lua` is on.
fn review_of(lua: &Lua, reviews: &Reviews) -> Option<Arc<ReviewContext>> {
    let key = lua.current_thread().to_pointer() as usize;
    reviews.borrow().get(&key).cloned()
}

/// `require("<plugin>.<file>")` loads `<plugin folder>/<file>.lua`, and nothing outside it.
fn install_require(lua: &Lua, source: &Source, plugin: &str) -> mlua::Result<()> {
    let loaded = lua.create_table()?;
    let (source, plugin) = (source.clone(), plugin.to_string());
    let require = lua.create_function(move |lua, module: String| {
        if module == "nit" {
            return Ok(Value::Table(lua.globals().get::<Table>("nit")?));
        }
        let cached: Value = loaded.get(module.as_str())?;
        if !cached.is_nil() {
            return Ok(cached);
        }
        let rest = module
            .strip_prefix(&format!("{plugin}."))
            .filter(|r| !r.is_empty() && r.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.'))
            .filter(|r| !r.split('.').any(str::is_empty))
            .ok_or_else(|| {
                Error::runtime(format!(
                    "require(\"{module}\"): a plugin can only require its own files, like \"{plugin}.api\""
                ))
            })?;
        let file = format!("{}.lua", rest.replace('.', "/"));
        let text = match &source {
            Source::Dir(dir) => std::fs::read_to_string(dir.join(&file)),
            Source::Embedded(core) => core
                .file(&file)
                .map(str::to_string)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "missing")),
        }
        .map_err(|_| Error::runtime(format!("require(\"{module}\"): there's no {plugin}/{file}")))?;
        let value: Value = lua.load(text).set_name(format!("@{plugin}/{file}")).eval()?;
        loaded.set(module.as_str(), value.clone())?;
        Ok(value)
    })?;
    lua.globals().set("require", require)
}
