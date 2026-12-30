//! Security scanners, built into nit: each scanner nit knows that is on your PATH, and each one a
//! plugin of yours adds, scans the review in its own worktree, so it reads the repository's own
//! config (Trivy's `trivy.yaml` and `.trivyignore`). Every one prints SARIF, the one format nit
//! reads. On a review with a pull request, GitHub's Dependabot and code scanning alerts show
//! beside them. What they find goes to the page as a `security` live event.
//!
//! A scan is kept by its patch and settings: loading the same review again shows it at once, and
//! a scan for an older patch is stopped, each scanner's process group with it.

mod sarif;
mod scanners;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use nit_plugins::forge;
use std::time::Instant;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::api::{fail, ok, ApiResult};
use super::state::{AppState, Shared};
use nit_app::conf::file::ConfigFile;
use nit_app::conf::settings::Security;
use nit_app::types::{
    now_ms, LiveEvent, ScannerRun, ScannerSource, ScannerState, SecurityFinding, SecurityLevel,
    SecurityScan,
};
use nit_repo::github::alerts::{Alerts, SecurityAlerts, CODE_SCANNING, DEPENDABOT};

pub(super) fn routes() -> Router<Shared> {
    Router::new().route(
        "/security/scanners",
        get(|State(s): State<Shared>| listed(Arc::clone(&s.plugins))),
    )
}

/// Starting a scan: it needs an `Idempotency-Key`.
pub(super) fn keyed_routes() -> Router<Shared> {
    Router::new().route("/security/scans", post(scan_now))
}

/// The scans kept: a review switched back to an earlier patch shows its scan without running
/// the scanners again.
const KEPT: usize = 8;

/// The review's scan: the latest, the ones kept, and the one running; `changed` wakes whoever
/// waits for a scan to settle.
pub struct Scans(Mutex<Inner>, tokio::sync::Notify);

struct Inner {
    now: Option<SecurityScan>,
    kept: VecDeque<SecurityScan>,
    running: Option<tokio::task::AbortHandle>,
    /// The last `seq` given out.
    seq: u64,
}

impl Default for Scans {
    fn default() -> Self {
        Self(
            Mutex::new(Inner {
                now: None,
                kept: VecDeque::new(),
                running: None,
                seq: u64::try_from(now_ms()).unwrap_or(0),
            }),
            tokio::sync::Notify::new(),
        )
    }
}

impl Drop for Scans {
    /// The review closed: its scan stops, and each scanner's process group with it.
    fn drop(&mut self) {
        if let Some(task) = self.lock().running.take() {
            task.abort();
        }
    }
}

impl Scans {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        nit_app::sync::lock(&self.0)
    }

    #[must_use]
    pub fn now(&self) -> Option<SecurityScan> {
        self.lock().now.clone()
    }

    /// Makes `scan` the review's and tells the page.
    fn show(&self, s: &AppState, scan: SecurityScan) {
        let scan = self.set(scan);
        s.publish(&LiveEvent::Security { scan });
    }

    /// A running scan's news, unless a newer scan took its place.
    fn update(&self, s: &AppState, scan: SecurityScan) {
        let current = self
            .lock()
            .now
            .as_ref()
            .is_some_and(|n| n.key == scan.key && n.started_at == scan.started_at);
        if current {
            self.show(s, scan);
        }
    }

    /// Makes `scan` the review's, keeps it once settled, and wakes whoever waits for it.
    fn set(&self, scan: SecurityScan) -> SecurityScan {
        let scan = Self::set_in(&mut self.lock(), scan);
        self.1.notify_waiters();
        scan
    }

    /// Makes `scan` the review's and starts its task with `run`, in one step: the scan shown is
    /// always the one whose task runs. Opening a review starts its scan twice at once (the
    /// review's read and the page's ask); apart, the one shown could be the one whose task the
    /// other stopped, saying Scanning for good. A running scan of the same key goes on, unless
    /// `again`: `None` then.
    fn begin(
        &self,
        scan: SecurityScan,
        again: bool,
        run: impl FnOnce(&SecurityScan) -> tokio::task::AbortHandle,
    ) -> Option<SecurityScan> {
        let mut inner = self.lock();
        let current = inner.now.as_ref().filter(|n| n.key == scan.key);
        if !again && current.is_some_and(SecurityScan::running) {
            return None;
        }
        if let Some(old) = inner.running.take() {
            old.abort();
        }
        if scan.running() {
            inner.running = Some(run(&scan));
        }
        let scan = Self::set_in(&mut inner, scan);
        drop(inner);
        self.1.notify_waiters();
        Some(scan)
    }

    /// [`Self::set`] while its lock is held: numbered, kept once settled, and the review's.
    fn set_in(inner: &mut Inner, mut scan: SecurityScan) -> SecurityScan {
        inner.seq += 1;
        scan.seq = inner.seq;
        if !scan.running() {
            inner.kept.retain(|k| k.key != scan.key);
            inner.kept.push_front(scan.clone());
            inner.kept.truncate(KEPT);
        }
        inner.now = Some(scan.clone());
        scan
    }

    /// The scan `key` names once it has settled; still running after `most`, as it is then.
    async fn settled(&self, key: &str, most: std::time::Duration) -> Option<SecurityScan> {
        let wait = async {
            loop {
                let changed = self.1.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if let Some(now) = self.now().filter(|n| n.key == key && !n.running()) {
                    return now;
                }
                changed.await;
            }
        };
        match tokio::time::timeout(most, wait).await {
            Ok(scan) => Some(scan),
            Err(_) => self.now().filter(|n| n.key == key),
        }
    }
}

/// How long a scanner runs before nit's log says it is still running.
const SLOW: std::time::Duration = std::time::Duration::from_secs(20);

/// How long a co-review waits for the scanners before going on without them: a scan takes about
/// a second, a first one that fetches a database much longer.
const WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The scan of the review's patch as it stands, started if none is kept or running, once it has
/// settled; still running after [`WAIT`], as it is then.
pub async fn settled(s: &Shared) -> Option<SecurityScan> {
    let patch = s.patch(false).await;
    let key = start(s, &patch, false, false).await;
    s.security.settled(&key, WAIT).await
}

/// Scans the review's patch as it stands, unless its scan is kept or running; `again` scans even
/// so. Settles in the background: the page hears of it on the live connection.
pub fn scan(s: &Shared, again: bool) {
    let page = Arc::downgrade(s);
    tokio::spawn(async move {
        let Some(s) = page.upgrade() else { return };
        let patch = s.patch(false).await;
        start(&s, &patch, again, false).await;
    });
}

/// One scanner a scan runs, as the settings and this machine make it.
struct Plan {
    run: ScannerRun,
    /// The program found, then its arguments: empty when it doesn't run.
    command: Vec<String>,
    nothing_to_scan: Vec<i32>,
    /// Trivy, asked about its database first.
    database: bool,
}

fn run_of(id: &str, name: &str, source: ScannerSource, state: ScannerState) -> ScannerRun {
    ScannerRun {
        id: id.to_owned(),
        name: name.to_owned(),
        source,
        state,
        took_ms: None,
        found: 0,
        error: None,
        fix: None,
        link: None,
    }
}

/// Each scanner as `security` and this machine make it: off, missing, or to run in `root`.
/// `find` looks a program up, on your PATH or by its full path.
fn plans(
    security: &Security,
    plugins: &[nit_plugins::Scanner],
    _root: &Path,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<Plan> {
    let mut out = Vec::new();
    for p in plugins {
        let program = p.command.first().map_or("", String::as_str);
        if p.core {
            let off = !security.on(&p.id) || scanners::has_nothing_to_do(&p.id, security);
            let found = if off { None } else { find(program) };
            let state = match (off, &found) {
                (true, _) => ScannerState::Off,
                (false, None) => ScannerState::Missing,
                (false, Some(_)) => ScannerState::Running,
            };
            let mut run = run_of(&p.id, &p.name, ScannerSource::Nit, state);
            if state == ScannerState::Missing {
                run.fix.clone_from(&p.install);
                run.link.clone_from(&p.link);
            }
            let command = found.map_or_else(Vec::new, |program| {
                let mut c = vec![program.to_string_lossy().into_owned()];
                c.extend(p.command.iter().skip(1).cloned());
                c
            });
            out.push(Plan {
                run,
                command,
                nothing_to_scan: p.nothing_to_scan.clone(),
                database: scanners::needs_database(&p.id, security),
            });
            continue;
        }
        let found = find(program);
        let state = if found.is_some() {
            ScannerState::Running
        } else {
            ScannerState::Missing
        };
        let mut run = run_of(&p.id, &p.name, ScannerSource::Plugin, state);
        if found.is_none() {
            run.error = Some(format!(
                "Its command, {program}, isn't on your PATH. Install it, or fix the command in its plugin."
            ));
        }
        let command = found.map_or_else(Vec::new, |program| {
            let mut c = vec![program.to_string_lossy().into_owned()];
            c.extend(p.command.iter().skip(1).cloned());
            c
        });
        out.push(Plan {
            run,
            command,
            nothing_to_scan: p.nothing_to_scan.clone(),
            database: false,
        });
    }
    if security.github {
        for (id, name) in [(DEPENDABOT, "Dependabot"), (CODE_SCANNING, "Code scanning")] {
            out.push(Plan {
                run: run_of(id, name, ScannerSource::Github, ScannerState::Running),
                command: vec![],
                nothing_to_scan: vec![],
                database: false,
            });
        }
    }
    out
}

/// Starts the scan `patch` needs, and gives its key. Before Trivy has its database it waits for
/// `download`: you're asked before that first download.
async fn start(s: &Shared, patch: &str, again: bool, download: bool) -> String {
    let security = ConfigFile::shared().get().config.security.clone();
    let specs_plugins = Arc::clone(&s.plugins);
    let plugins = Arc::clone(&s.plugins);
    let theirs = tokio::task::spawn_blocking(move || {
        let mut all = specs_plugins.core_scanners();
        all.extend(specs_plugins.scanners());
        all
    })
    .await
    .unwrap_or_default();
    let theirs = plugins
        .resolve_scanners(theirs, &s.root.display().to_string())
        .await;
    let mut plans = plans(&security, &theirs, &s.root, scanners::find);
    let key = key_of(patch, &security, &plans);
    // Saying yes to the download scans again, Trivy with it.
    let again = again || download;
    let scans = &s.security;
    {
        let inner = scans.lock();
        let current = inner.now.as_ref().filter(|n| n.key == key);
        if !again && current.is_some_and(SecurityScan::running) {
            return key;
        }
        let kept = inner.kept.iter().find(|k| k.key == key).cloned();
        drop(inner);
        if let Some(kept) = kept.filter(|_| !again) {
            scans.show(s, kept);
            return key;
        }
    }
    for p in &mut plans {
        let runs = p.run.state == ScannerState::Running && !p.command.is_empty();
        if runs && p.database && !download {
            let program = PathBuf::from(&p.command[0]);
            if !scanners::has_database(&program, &s.root).await {
                p.run.state = ScannerState::NeedsDatabase;
                p.command.clear();
            }
        }
    }
    let scan = SecurityScan {
        seq: 0,
        key: key.clone(),
        started_at: now_ms(),
        scanners: plans.iter().map(|p| p.run.clone()).collect(),
        findings: vec![],
        outside: 0,
    };
    let changed: BTreeSet<String> = nit_code::patch::changed_paths(patch).into_iter().collect();
    let page = Arc::downgrade(s);
    let lowest = SecurityLevel::from(security.severity);
    let root = s.root.clone();
    let begun = scans.begin(scan, again, |scan| {
        tokio::spawn(finish(
            page,
            root,
            plans,
            changed,
            (lowest, security.everything),
            scan.clone(),
        ))
        .abort_handle()
    });
    if let Some(scan) = begun {
        s.publish(&LiveEvent::Security { scan });
    }
    key
}

/// The patch and everything that decides what scans it: the settings, and which scanners run
/// with which command.
fn key_of(patch: &str, security: &Security, plans: &[Plan]) -> String {
    let runs: Vec<String> = plans
        .iter()
        .map(|p| format!("{}:{:?}:{}", p.run.id, p.run.state, p.command.join(" ")))
        .collect();
    let settings = serde_json::to_string(security).unwrap_or_default();
    let said = format!("{settings}\n{}", runs.join("\n"));
    format!(
        "{}·{}",
        nit_repo::review_patch::patch_hash(patch),
        nit_repo::review_patch::patch_hash(&said)
    )
}

/// What one scanner's run came to: its run as it ended, what it found in the changed files and
/// how many more elsewhere.
type Ran = (ScannerRun, Vec<SecurityFinding>, usize);

enum Outcome {
    Ran(Vec<Ran>),
    /// GitHub has no pull request to ask about: its alerts don't show.
    NoPullRequest,
}

async fn finish(
    page: Weak<AppState>,
    root: PathBuf,
    plans: Vec<Plan>,
    changed: BTreeSet<String>,
    (lowest, everything): (SecurityLevel, bool),
    mut scan: SecurityScan,
) {
    let changed = Arc::new(changed);
    // Dropped when this scan is stopped: every scanner still running stops with it.
    let mut set = tokio::task::JoinSet::new();
    let mut github = false;
    for p in plans {
        if p.run.state != ScannerState::Running {
            continue;
        }
        if p.run.source == ScannerSource::Github {
            github = true;
            continue;
        }
        let (root, changed) = (root.clone(), Arc::clone(&changed));
        set.spawn(async move { run_scanner(&p, &root, &changed, (lowest, everything)).await });
    }
    if github {
        let (page, changed) = (page.clone(), Arc::clone(&changed));
        set.spawn(async move {
            let Some(s) = page.upgrade() else {
                return Outcome::NoPullRequest;
            };
            let Some(remote) = nit_repo::git::origin(&s.root).await else {
                return Outcome::NoPullRequest;
            };
            let started = Instant::now();
            let alerts = match alerts_through_plugin(&s, &remote).await {
                Some(alerts) => Some(alerts),
                None => s.github.alerts().await,
            };
            match alerts {
                Some(alerts) => Outcome::Ran(github_runs(
                    alerts,
                    &changed,
                    everything,
                    lowest,
                    took(started),
                )),
                None => Outcome::NoPullRequest,
            }
        });
    }
    let mut found: BTreeMap<String, (Vec<SecurityFinding>, usize)> = BTreeMap::new();
    // A scanner still running long after the others usually ends: said once in nit's log, by name.
    let slow = tokio::time::sleep(SLOW);
    tokio::pin!(slow);
    let mut said_slow = false;
    loop {
        let done = tokio::select! {
            done = set.join_next() => match done {
                Some(done) => done,
                None => break,
            },
            () = &mut slow, if !said_slow => {
                said_slow = true;
                say_slow(&scan);
                continue;
            }
        };
        match done {
            Ok(Outcome::Ran(runs)) => {
                for (run, findings, outside) in runs {
                    found.insert(run.id.clone(), (findings, outside));
                    if let Some(at) = scan.scanners.iter_mut().find(|r| r.id == run.id) {
                        *at = run;
                    }
                }
            }
            Ok(Outcome::NoPullRequest) => {
                scan.scanners.retain(|r| r.source != ScannerSource::Github);
            }
            // Its run is marked as stopped without a word below; the log says how it stopped.
            Err(e) => nit_app::term::warn(&format!("Security: a scanner's task ended: {e}")),
        }
        if !set.is_empty() {
            gather(&mut scan, &found);
            let Some(s) = page.upgrade() else { return };
            s.security.update(&s, scan.clone());
        }
    }
    // A scanner whose task ended without a word.
    for run in scan
        .scanners
        .iter_mut()
        .filter(|r| r.state == ScannerState::Running)
    {
        run.state = ScannerState::Failed;
        run.error = Some(format!("{} stopped without saying why.", run.name));
    }
    gather(&mut scan, &found);
    let Some(s) = page.upgrade() else { return };
    s.security.lock().running = None;
    s.security.update(&s, scan);
}

/// One scanner of a scan, run in `root`: its run as it ended, with what it found.
async fn run_scanner(
    p: &Plan,
    root: &Path,
    changed: &BTreeSet<String>,
    (lowest, everything): (SecurityLevel, bool),
) -> Outcome {
    let started = Instant::now();
    let scope = sarif::Scope {
        scanner: &p.run.id,
        name: &p.run.name,
        root,
        changed,
        everything,
        lowest,
    };
    let read = sarif::run(root, &p.run.name, &p.command, &p.nothing_to_scan)
        .await
        .and_then(|out| sarif::read(&out, &scope));
    let mut run = p.run.clone();
    run.took_ms = Some(took(started));
    Outcome::Ran(vec![match read {
        Ok((found, outside)) => {
            run.state = ScannerState::Done;
            run.found = found.len();
            (run, found, outside)
        }
        Err(e) => {
            run.state = ScannerState::Failed;
            run.error = Some(e);
            (run, vec![], 0)
        }
    }])
}

/// Names in nit's log the scanners of `scan` still running after [`SLOW`].
fn say_slow(scan: &SecurityScan) {
    let still: Vec<&str> = scan
        .scanners
        .iter()
        .filter(|r| r.state == ScannerState::Running)
        .map(|r| r.name.as_str())
        .collect();
    nit_app::term::warn(&format!(
        "Security: {} still running after {} s",
        still.join(", "),
        SLOW.as_secs()
    ));
}

fn took(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Every scanner's findings as one list, worst first.
fn gather(scan: &mut SecurityScan, found: &BTreeMap<String, (Vec<SecurityFinding>, usize)>) {
    let mut all: Vec<SecurityFinding> = found.values().flat_map(|(f, _)| f.clone()).collect();
    sarif::sort(&mut all);
    scan.findings = all;
    scan.outside = found.values().map(|(_, outside)| outside).sum();
}

/// The command that gives the GitHub CLI's sign-in the scope security alerts need.
const SCOPE_FIX: &str = "gh auth refresh -s security_events";

/// GitHub's alerts through the forge plugin. None when nit's own code reads them: the forge doesn't
/// provide them, or the plugin isn't signed in yet. A forge that failed says so on both runs.
async fn alerts_through_plugin(
    s: &AppState,
    remote: &nit_repo::git::Remote,
) -> Option<SecurityAlerts> {
    let state = s.github.current(false).await;
    let ready = state.ready()?;
    let context = Arc::new(super::plugins::review_context(s).await);
    let input = forge::SecurityAlertsInput {
        owner: remote.owner.clone(),
        name: remote.name.clone(),
        number: ready.pr.number,
    };
    match s
        .plugins
        .forge::<forge::SecurityAlerts>(&remote.host, &input, context)
        .await
    {
        Ok(alerts) => Some(alerts_of(alerts)),
        Err(e) if super::plugins::use_own(&e) => None,
        Err(e) => {
            let failed = || Alerts::Failed(e.to_string());
            Some(SecurityAlerts {
                dependabot: failed(),
                code_scanning: failed(),
                settings: format!(
                    "https://{}/{}/{}/settings/security_analysis",
                    remote.host, remote.owner, remote.name
                ),
            })
        }
    }
}

/// A forge plugin's alerts as the server's.
fn alerts_of(alerts: forge::Alerts) -> SecurityAlerts {
    let run = |run: forge::AlertRun| match run {
        forge::AlertRun::Found { alerts } => Alerts::Found(alerts),
        forge::AlertRun::NoAccess { message } => Alerts::NoAccess(message),
        forge::AlertRun::Disabled { message } => Alerts::Disabled(message),
        forge::AlertRun::Failed { message } => Alerts::Failed(message),
    };
    SecurityAlerts {
        dependabot: run(alerts.dependabot),
        code_scanning: run(alerts.code_scanning),
        settings: alerts.settings,
    }
}

/// GitHub's alerts as two runs: Dependabot's and code scanning's, each with its findings in the
/// changed files at `lowest` or worse, or why there are none.
fn github_runs(
    alerts: SecurityAlerts,
    changed: &BTreeSet<String>,
    everything: bool,
    lowest: SecurityLevel,
    took_ms: u64,
) -> Vec<Ran> {
    let kinds = [
        (DEPENDABOT, "Dependabot", alerts.dependabot),
        (CODE_SCANNING, "Code scanning", alerts.code_scanning),
    ];
    kinds
        .into_iter()
        .map(|(id, name, got)| {
            let mut run = run_of(id, name, ScannerSource::Github, ScannerState::Done);
            run.took_ms = Some(took_ms);
            match got {
                Alerts::Found(all) => {
                    let shown = all.into_iter().filter(|f| f.severity <= lowest);
                    let (mut here, elsewhere): (Vec<_>, Vec<_>) =
                        shown.partition(|f| everything || changed.contains(&f.path));
                    sarif::sort(&mut here);
                    run.found = here.len();
                    return (run, here, elsewhere.len());
                }
                Alerts::NoAccess(said) => {
                    run.state = ScannerState::NoAccess;
                    run.error = Some(format!(
                        "Your GitHub sign-in can't read {name} alerts. GitHub said: {said}"
                    ));
                    run.fix = Some(SCOPE_FIX.to_owned());
                    run.link = Some("https://github.com/settings/tokens".to_owned());
                }
                Alerts::Disabled(said) => {
                    run.state = ScannerState::Disabled;
                    run.error = Some(format!(
                        "{name} alerts are off for this repository. GitHub said: {said}"
                    ));
                    run.link = Some(alerts.settings.clone());
                }
                Alerts::Failed(said) => {
                    run.state = ScannerState::Failed;
                    run.error = Some(format!("GitHub didn't give its {name} alerts: {said}"));
                }
            }
            (run, vec![], 0)
        })
        .collect()
}

#[derive(Deserialize)]
struct ScanNow {
    #[serde(default)]
    again: bool,
    /// You said yes to Trivy's first download of its database.
    #[serde(default)]
    download: bool,
}

/// `/api/security/scan`: the review's scan as it stands.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ScanAnswer {
    pub scan: Option<SecurityScan>,
}

/// Scans now: `again` even when this patch's scan is kept. The scan settles on the live
/// connection.
async fn scan_now(State(s): State<Shared>, Json(body): Json<ScanNow>) -> ApiResult {
    let patch = s.patch(false).await;
    start(&s, &patch, body.again, body.download).await;
    ok(ScanAnswer {
        scan: s.security.now(),
    })
}

/// `/api/security/scanners`: every scanner Settings lists, with whether it is on and installed.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Scanners {
    pub scanners: Vec<ScannerSetting>,
}

/// One scanner as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ScannerSetting {
    pub id: String,
    pub name: String,
    pub source: ScannerSource,
    /// What it looks for, in a few words.
    pub about: String,
    /// The config.toml key that turns it on and off; none for a plugin's, which its plugin turns
    /// off.
    pub key: Option<String>,
    pub on: bool,
    /// Found on your PATH; GitHub's always are.
    pub installed: bool,
    /// The command that installs it, when nit knows one.
    pub install: Option<String>,
    /// Where its own install guide is.
    pub link: Option<String>,
}

/// Every scanner Settings lists, in its order: nit's, your plugins', then GitHub's alerts.
pub(crate) fn listing(
    security: &Security,
    plugins: &[nit_plugins::Scanner],
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Scanners {
    let mut scanners: Vec<ScannerSetting> = Vec::new();
    scanners.extend(plugins.iter().map(|p| {
        if p.core {
            return ScannerSetting {
                id: p.id.clone(),
                name: p.name.clone(),
                source: ScannerSource::Nit,
                about: p.about.clone(),
                key: Some(format!("security.{}.on", p.id)),
                on: security.on(&p.id),
                installed: p.command.first().and_then(|c| find(c)).is_some(),
                install: p.install.clone(),
                link: p.link.clone(),
            };
        }
        let plugin =
            p.id.split_once('.')
                .map_or(p.id.as_str(), |(plugin, _)| plugin);
        ScannerSetting {
            id: p.id.clone(),
            name: p.name.clone(),
            source: ScannerSource::Plugin,
            about: if p.about.is_empty() {
                format!("From your plugin {plugin}.")
            } else {
                p.about.clone()
            },
            key: None,
            on: true,
            installed: p.command.first().and_then(|c| find(c)).is_some(),
            install: p.install.clone(),
            link: p.link.clone(),
        }
    }));
    scanners.push(ScannerSetting {
        id: "github".into(),
        name: "GitHub alerts".into(),
        source: ScannerSource::Github,
        about: "Dependabot and code scanning alerts for the changed files, on a review with a pull request.".into(),
        key: Some("security.github".into()),
        on: security.github,
        installed: true,
        install: None,
        link: None,
    });
    Scanners { scanners }
}

/// The listing, as config.toml and your PATH stand now.
pub(crate) async fn listed(plugins: Arc<nit_plugins::Plugins>) -> ApiResult {
    let security = ConfigFile::shared().get().config.security.clone();
    let listed = tokio::task::spawn_blocking(move || {
        let mut all = plugins.core_scanners();
        all.extend(plugins.scanners());
        listing(&security, &all, scanners::find)
    })
    .await
    .map_err(|e| fail(500, e.to_string()))?;
    ok(listed)
}

#[cfg(test)]
mod tests;
