//! The language servers a repository can turn on, and which one answers for a file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::{fail, internal, ok, q, ApiError, ApiResult, Q};
use super::ops::NoInput;
use super::servers::Lineup;
use super::state::{AppState, Shared};
use nit_app::conf::file::ConfigFile;
use nit_app::sync::lock;
use nit_app::term;
use nit_code::patch::changed_paths;
use nit_repo::packages::{self, Problem};
use nit_repo::{categories, git};

/// How long the repository's own languages are kept before its files are listed again.
const OWN_LANGUAGES_FOR: Duration = Duration::from_secs(30);

/// The file extensions of the repository's own code: tracked files that aren't tests (or their
/// fixtures), generated or docs, by your patterns and by name and place. Listing and sorting
/// every file is slow in a large repository and asked on every file you open, so the answer is
/// kept for half a minute; a new language or pattern shows up after that.
pub(super) async fn own_extensions(s: &AppState) -> Arc<BTreeSet<String>> {
    if let Some((at, kept)) = lock(&s.own_extensions).as_ref() {
        if at.elapsed() < OWN_LANGUAGES_FOR {
            return Arc::clone(kept);
        }
    }
    let patterns = categories::Yours::new(&ConfigFile::shared().get().config.files);
    let extensions: BTreeSet<String> = git::ls_files(&s.root)
        .await
        .iter()
        .filter(|f| categories::is_source(f, &patterns))
        .filter_map(|f| Some(Path::new(f).extension()?.to_str()?.to_owned()))
        .collect();
    let extensions = Arc::new(extensions);
    *lock(&s.own_extensions) = Some((Instant::now(), Arc::clone(&extensions)));
    extensions
}

/// What answers go to definition, references and hover: each provider, its state, and (with
/// `path`) which one answers for that file. Only reports: it never starts a language server.
/// A server that is installed but not turned on for the repository is `disabled`.
pub(super) async fn intel_status(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let on = s.intel_on().await;
    let mut providers = Vec::new();
    let path = q(&query, "path");
    // Settings lists every server nit has (`all=1`); the outline's popover, this repository's.
    let all = q(&query, "all") == "1";
    let own = own_extensions(&s).await;
    let changed = s.changed_paths().await;
    let problem = packages::problem(&s.root, &changed);
    for server in &s.intel.now() {
        let enabled = on.iter().any(|id| id == server.id());
        // Started by an agent's question for this review, off for the repository.
        let agent = !enabled && lock(&s.agent_intel).contains(server.id());
        // A language is offered when the repository has code of its own in it (a test's
        // fixtures don't count), or the review itself touches it: the file you are on, or any
        // changed file, tests and new files included. One turned on stays, so it can be turned off.
        let in_use = own.iter().any(|ext| server.serves(&format!("x.{ext}")))
            || (!path.is_empty() && server.serves(path))
            || changed.iter().any(|p| server.serves(p));
        if !enabled && !agent && !in_use && !all {
            continue;
        }
        providers.push(describe(&s, server, &on, in_use, problem.as_ref()).await);
    }
    providers.push(own_reading());
    let file = if path.is_empty() {
        None
    } else {
        let answering = s.server_for(path).await.map(|l| l.id().to_owned());
        let lineup = Lineup::of(&ConfigFile::shared().get().config);
        // A file no language of nit's has is in the language of yours that serves it.
        let language = lineup.language_of(path).map(str::to_owned).or_else(|| {
            s.intel
                .now()
                .iter()
                .find(|l| l.serves(path) && !lineup.is_linter(l.id()))
                .map(|l| l.id().to_owned())
        });
        Some(AnsweredFile {
            path: path.to_owned(),
            provider: answering
                .or_else(|| nit_core::Lang::from_path(path).map(|_| OWN_READING.to_owned())),
            language,
        })
    };
    ok(IntelStatus { providers, file })
}

/// A language server as the page shows it: its state for this repository (`on` lists those
/// turned on), its program and version, and what to know before turning it on. Only reports:
/// the status looks for the server's program, and asks its version once.
pub(super) async fn describe(
    s: &AppState,
    server: &nit_lsp::Lsp,
    on: &[String],
    in_use: bool,
    problem: Option<&Problem>,
) -> IntelProvider {
    let enabled = on.iter().any(|id| id == server.id());
    // Started by an agent's question for this review, off for the repository.
    let agent = !enabled && lock(&s.agent_intel).contains(server.id());
    let lsp = server.status().await;
    let state = match ProviderState::of(&lsp.phase) {
        state @ (ProviderState::NotInstalled | ProviderState::Installing) => state,
        _ if !enabled && !agent => ProviderState::Disabled,
        state => state,
    };
    IntelProvider {
        program: lsp
            .program
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned()),
        source: Source::Lsp,
        languages: lsp.extensions,
        state,
        enabled,
        for_agent: agent,
        in_use: enabled || agent || in_use,
        version: lsp.version,
        note: lsp.note,
        install: lsp.install.map(str::to_owned),
        install_failed: lsp.install_failed,
        caution: lsp.caution.map(str::to_owned),
        warning: problem
            .filter(|_| lsp.id == TYPESCRIPT)
            .map(|p| p.warning.to_owned()),
        extensions: None,
        id: lsp.id,
        name: lsp.name,
    }
}

/// `/api/intel/status`: what answers go to definition, references and hover.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct IntelStatus {
    pub(crate) providers: Vec<IntelProvider>,
    /// Which provider answers for the file asked about.
    pub(crate) file: Option<AnsweredFile>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct AnsweredFile {
    path: String,
    provider: Option<String>,
    /// The language it is in, by its id in Settings → Languages: nit's (`typescript`),
    /// or yours that serves it.
    language: Option<String>,
}

/// A code-intelligence provider: a language server, or nit's own reading.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct IntelProvider {
    id: String,
    name: String,
    program: Option<String>,
    source: Source,
    languages: Vec<String>,
    state: ProviderState,
    /// Turned on for this repository.
    enabled: bool,
    /// Off for the repository, and started by an agent's question for this review.
    for_agent: bool,
    /// For a language this repository has, or the review touches, or turned on.
    in_use: bool,
    version: Option<String>,
    /// Why it is off, or how to install one.
    note: Option<String>,
    /// When none is installed, just the command that installs one, to run or copy.
    install: Option<String>,
    /// When none is installed, why the last try at installing one failed.
    install_failed: Option<String>,
    /// What turning it on lets run (the branch's own build files), when anything beyond reading.
    caution: Option<String>,
    /// What about the checkout makes its answers poor (packages not installed), if anything.
    warning: Option<String>,
    /// nit's own reading only: the files of each language it reads, by the language's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    extensions: Option<BTreeMap<String, Vec<String>>>,
}

impl IntelProvider {
    /// Turned on for this repository, or started for an agent's question.
    pub(super) fn is_on(&self) -> bool {
        self.enabled || self.for_agent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "IntelSource"))]
pub(crate) enum Source {
    Lsp,
    TreeSitter,
}

/// A provider's state; `disabled` is a server installed and not turned on for the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "IntelState"))]
pub(crate) enum ProviderState {
    NotInstalled,
    Installing,
    Disabled,
    Idle,
    Starting,
    Loading,
    Ready,
    Restarting,
    Off,
}

impl ProviderState {
    fn of(phase: &nit_lsp::Phase) -> Self {
        use nit_lsp::Phase;
        match phase {
            Phase::NotInstalled => Self::NotInstalled,
            Phase::Installing => Self::Installing,
            Phase::Idle => Self::Idle,
            Phase::Starting => Self::Starting,
            Phase::Loading => Self::Loading,
            Phase::Ready => Self::Ready,
            Phase::Restarting => Self::Restarting,
            Phase::Off(_) => Self::Off,
        }
    }
}

/// The id of nit's own reading among the providers.
const OWN_READING: &str = "tree-sitter";

/// nit's own reading of the code, in every language it has a grammar for: the same for every
/// repository, so nit's own Settings lists it too, with no review open (`daemon/settings.rs`).
#[must_use]
pub(crate) fn own_reading() -> IntelProvider {
    use nit_core::Lang;
    IntelProvider {
        id: OWN_READING.to_owned(),
        name: "Syntax".to_owned(),
        program: None,
        source: Source::TreeSitter,
        languages: Lang::ALL.iter().map(|l| l.name().to_owned()).collect(),
        extensions: Some(
            Lang::ALL
                .iter()
                .map(|l| {
                    let files = l.spec().extensions.iter().map(|e| (*e).to_owned());
                    (l.name().to_owned(), files.collect())
                })
                .collect(),
        ),
        state: ProviderState::Ready,
        enabled: true,
        for_agent: false,
        in_use: true,
        version: None,
        note: Some("Always on: nit's own reading of the code. Turn a language server on for this repository for exact answers.".to_owned()),
        install: None,
        install_failed: None,
        caution: None,
        warning: None,
    }
}

/// What an agent's question does with the language servers for `paths` (the file it asks about,
/// or the change's files): one that is installed, off for the repository and runs nothing of the
/// branch (no `caution`, no program inside the checkout at `root`) is started for this review
/// when `auto` allows, and kept in `mine`; it is never turned on in the reviewer's config (`on`).
/// One that would run the branch's build files, or that you declared, is never started this way.
/// Gives a line for each server the answer comes without: still loading, or off and why.
pub(super) async fn for_agent(
    servers: &[Arc<nit_lsp::Lsp>],
    paths: &[String],
    on: &[String],
    mine: &Mutex<BTreeSet<String>>,
    auto: bool,
    lineup: &Lineup,
) -> Vec<ServerNote> {
    use nit_lsp::Phase;
    let mut notes = Vec::new();
    // Only the server chosen for a file's language answers for it; a linter never does.
    let answers = |l: &nit_lsp::Lsp, p: &str| {
        l.serves(p)
            && lineup
                .answers(p)
                .map_or(!lineup.is_linter(l.id()), |id| id == l.id())
    };
    let mut answering = Vec::new();
    for server in servers.iter().filter(|l| on.iter().any(|o| o == l.id())) {
        if server.usable().await {
            answering.push(server);
        }
    }
    let unanswered = |p: &&String| !answering.iter().any(|l| answers(l, p));
    for server in servers {
        let id = server.id();
        if on.iter().any(|o| o == id)
            || !paths.iter().filter(unanswered).any(|p| answers(server, p))
        {
            continue;
        }
        let status = server.status().await;
        if !status.phase.has_program() {
            continue;
        }
        let name = status.name.clone();
        if !lock(mine).contains(id) {
            let why = server.held_back().await;
            if why.is_some() || !auto {
                notes.push(ServerNote::Off { name, why });
                continue;
            }
            lock(mine).insert(id.to_owned());
            // The start runs on in the background; the question doesn't wait for it.
            let _ = server.start(Duration::ZERO).await;
        }
        match server.status().await.phase {
            Phase::Ready => {}
            Phase::Off(why) => notes.push(ServerNote::OffHere { name, why }),
            _ => notes.push(ServerNote::Loading { name }),
        }
    }
    notes
}

/// Why an agent's answer comes without a language server.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ServerNote {
    /// Installed and off for the repository, and not started for the agent: because of `why`
    /// (it would run the branch's files, or you declared it), or because agents may not start it.
    Off { name: String, why: Option<String> },
    /// Started for this review, and stopped (`why`).
    OffHere { name: String, why: String },
    /// Started for the agent, and still reading the project.
    Loading { name: String },
}

impl std::fmt::Display for ServerNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let own = "so this is nit's own reading";
        match self {
            Self::Off { name, why } => {
                write!(f, "{name} server is installed and off for this repository, {own}. ")?;
                match why {
                    Some(why) => write!(f, "{why} Turn it on in Settings → Languages for exact answers."),
                    None => write!(f, "Turn it on in Settings → Languages, or let agents start it in Settings → MCP, for exact answers."),
                }
            }
            Self::OffHere { name, why } => {
                write!(f, "{name} server is off for this review ({why}), {own}.")
            }
            Self::Loading { name } => write!(
                f,
                "{name} server is loading this project for the agent, {own}: types and exact callers once it has loaded. Ask again."
            ),
        }
    }
}

impl AppState {
    /// [`for_agent`] for this review's servers, as `ai.start-language-servers` allows.
    pub(super) async fn servers_for_agent(&self, paths: &[String]) -> Vec<ServerNote> {
        let config = ConfigFile::shared().get();
        let on = self.intel_on().await;
        for_agent(
            &self.intel.now(),
            paths,
            &on,
            &self.agent_intel,
            config.config.ai.start_language_servers,
            &Lineup::of(&config.config),
        )
        .await
    }
}

/// The language server that reads a checkout's JavaScript packages.
pub(super) const TYPESCRIPT: &str = "typescript";

/// What is wrong with the checkout's packages for the TypeScript server's types (none installed,
/// or the main clone's while the review changes them), when that server answers for `path`.
pub(super) async fn packages_for(s: &AppState, path: &str) -> Option<Problem> {
    s.server_for(path).await.filter(|l| l.id() == TYPESCRIPT)?;
    packages::problem(&s.root, &s.changed_paths().await)
}

/// Installs the checkout's own packages, then restarts the TypeScript server to read them.
pub(super) async fn install_packages(State(s): State<Shared>) -> ApiResult {
    let Some(problem) = packages::problem(&s.root, &s.changed_paths().await) else {
        return ok(json!({"installed": true}));
    };
    packages::install(&s.root, &problem.install)
        .await
        .map_err(|why| fail(500, format!("{} didn't install: {why}", problem.install)))?;
    for server in s.intel.now().iter().filter(|l| l.id() == TYPESCRIPT) {
        server.stop().await;
    }
    ok(json!({"installed": true}))
}

#[derive(Deserialize)]
pub(super) struct IntelSwitch {
    /// On or off for this repository; null puts it back to its language's default.
    #[serde(default)]
    on: Option<bool>,
}

/// Turns a language server on or off for this repository, or back to its language's default.
/// Off stops it; on starts it at the next question about a file it serves.
pub(super) async fn intel_switch(
    State(s): State<Shared>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<IntelSwitch>,
) -> ApiResult {
    if !s.intel.now().iter().any(|l| l.id() == id) {
        return Err(fail(404, "no such language server"));
    }
    s.set_intel(&id, body.on).await.map_err(internal)?;
    ok(json!({"enabled": s.intel_on().await}))
}

/// Installs a language server on this machine, with nit's own command for it: the page names the
/// server and never the command. Answers once it has started; the status says how it goes.
pub(super) async fn intel_install(
    State(s): State<Shared>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult {
    let servers = s.intel.now();
    let server = servers.iter().find(|l| l.id() == id);
    let server = server.ok_or_else(|| fail(404, "no such language server"))?;
    let name = server.id().to_owned();
    let ended = move |failed: Option<&str>| match failed {
        None => term::log(&format!("↓ Installed the {name} language server"), &[]),
        Some(why) => term::log(
            &format!("↓ The {name} language server didn't install"),
            &[why.to_owned()],
        ),
    };
    if server.install(ended).map_err(|why| fail(400, why))? {
        term::log(&format!("↓ Installing the {id} language server"), &[]);
    }
    ok(json!({"installing": true}))
}

/// The most files whose errors are asked for: the changed ones first, then the files holding
/// the uses impact lists.
const MOST_DIAGNOSED: usize = 40;
/// How long the servers have, in all, to say what is wrong in them.
const DIAGNOSE_WITHIN: Duration = Duration::from_secs(3);
/// Unresolved imports past this many (or past half the errors) are the checkout's packages
/// missing, not the change.
const MOST_UNRESOLVED: usize = 5;

/// Whether an error says an import doesn't resolve: the packages aren't there.
fn unresolved(problem: &nit_lsp::Problem) -> bool {
    matches!(
        problem.code.as_deref(),
        Some("2307" | "2792" | "2875" | "E0432" | "E0433")
    ) || [
        "Cannot find module",
        "unresolved import",
        "could not be resolved",
    ]
    .iter()
    .any(|m| problem.message.contains(m))
}

/// `change.introduced`: the errors the change introduces, for the diff's gutter and the file
/// list, as [`introduced`] gives them to an agent.
pub(super) async fn change_introduced(s: Shared, _: NoInput) -> Result<Introduced, ApiError> {
    Ok(judged(&s).await)
}

/// The errors this change introduces, as an agent's tool reads them.
pub(crate) async fn introduced(s: &AppState) -> Value {
    json!(judged(s).await)
}

/// The errors this change introduces, as the language servers see them: in the changed files and
/// the files that use what changed, only those on a line the change touched (`changed`) or at a
/// use of a changed name (`use`). `cantTell` when the checkout can't be judged (its packages
/// aren't installed, or most errors are unresolved imports); `notes` for servers loading or off.
async fn judged(s: &AppState) -> Introduced {
    let patch = s.patch(false).await;
    let files = s.nav.diff_files(&patch).await;
    let changed = changed_paths(&patch);
    // Judged first, before anything starts: without its packages a checkout's errors are the
    // setup's, and an answer from them would blame the author.
    if let Some(problem) = packages::problem(&s.root, &changed) {
        let reason = problem.warning.trim_end_matches('.').to_owned() + ".";
        return Introduced::NotInstalled {
            cant_tell: format!(
                "can't tell which errors are the change's: {reason} Install them with `{}`, then ask again.",
                problem.install
            ),
            reason,
            install: problem.install,
        };
    }
    let added: HashMap<String, std::collections::HashSet<u32>> = files
        .iter()
        .map(|f| {
            (
                f.name.clone(),
                nit_code::patch::changed_lines(f).0.into_iter().collect(),
            )
        })
        .collect();
    // The uses impact lists, by place, with the name each uses.
    let impact = s.nav.impact(&patch).await;
    let mut uses: HashMap<(String, u32), String> = HashMap::new();
    for symbol in impact["symbols"].as_array().into_iter().flatten() {
        let name = symbol["name"].as_str().unwrap_or_default();
        for place in symbol["places"].as_array().into_iter().flatten() {
            if let (Some(path), Some(line)) = (place["path"].as_str(), place["line"].as_u64()) {
                let line = u32::try_from(line).unwrap_or(0);
                uses.insert((path.to_owned(), line), name.to_owned());
            }
        }
    }
    let mut asked: Vec<String> = changed
        .iter()
        .filter(|p| s.root.join(p).is_file())
        .cloned()
        .collect();
    for (path, _) in uses.keys() {
        if !asked.contains(path) {
            asked.push(path.clone());
        }
    }
    asked.truncate(MOST_DIAGNOSED);
    // The servers for them start as an agent's other questions start them.
    let mut servers = s.servers_for_agent(&asked).await;
    let mut notes = Vec::new();
    // Each file goes to the server that answers for it and to its linters: their problems are
    // merged, one of each.
    let mut by_server: Vec<(Arc<nit_lsp::Lsp>, Vec<String>)> = Vec::new();
    for path in &asked {
        let mut checking = s.linters_for(path).await;
        checking.extend(s.server_for(path).await);
        for server in checking {
            match by_server.iter_mut().find(|(l, _)| l.id() == server.id()) {
                Some((_, paths)) => paths.push(path.clone()),
                None => by_server.push((server, vec![path.clone()])),
            }
        }
    }
    let (mut unanswered, mut sent, mut all) = (Vec::new(), 0usize, Vec::new());
    for (server, paths) in &by_server {
        match server.diagnostics(paths, DIAGNOSE_WITHIN).await {
            nit_lsp::code_intel::Answer::Found(found) => {
                sent += paths.len();
                unanswered.extend(found.unanswered);
                if let Some(why) = found.failed {
                    notes.push(format!("The {} server couldn't answer: {why}", server.id()));
                }
                all.extend(found.errors);
            }
            nit_lsp::code_intel::Answer::NotReady => notes.push(format!(
                "The {} server is still loading the project: ask checks again for the errors the change introduces.",
                server.id()
            )),
            nit_lsp::code_intel::Answer::Unavailable(why) => notes.push(why),
        }
    }
    let all = merged(all);
    let broken = all.iter().filter(|p| unresolved(p)).count();
    if broken >= MOST_UNRESOLVED || (broken > 0 && broken * 2 > all.len()) {
        return Introduced::Unresolved {
            cant_tell: format!("can't tell which errors are the change's: {broken} of {} errors are imports that don't resolve, so this checkout's packages aren't all here. Install them (the page's packages card, or the project's install) and ask again.", all.len()),
            reason: format!("{broken} of {} errors are imports that don't resolve: the packages aren't all installed.", all.len()),
            notes: said(&servers, notes),
        };
    }
    // A server that answered isn't loading for this question, whatever it said when it started.
    if sent > 0 {
        servers.retain(|n| !matches!(n, ServerNote::Loading { .. }));
    }
    let (errors, other) = attributed(all, &added, &uses);
    Introduced::Judged {
        errors,
        other,
        answered: sent.saturating_sub(unanswered.len()),
        unanswered,
        notes: said(&servers, notes),
    }
}

/// The errors the change introduces, by the language servers (`change.introduced`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(untagged, rename_all_fields = "camelCase")]
pub(super) enum Introduced {
    Judged {
        errors: Vec<IntroducedError>,
        /// Errors in these files that are neither: not counted as the change's.
        other: usize,
        /// Files the servers said nothing on in time: not clean, unknown.
        unanswered: Vec<String>,
        answered: usize,
        /// Servers loading, off, or that couldn't answer.
        notes: Vec<String>,
    },
    /// The checkout's packages aren't installed: its errors would be the setup's.
    NotInstalled {
        cant_tell: String,
        /// The reason alone in words ("Packages aren't installed here, …").
        reason: String,
        /// The command that installs the checkout's own.
        install: String,
    },
    /// Most errors are imports that don't resolve: the packages aren't all here.
    Unresolved {
        cant_tell: String,
        reason: String,
        notes: Vec<String>,
    },
}

/// An error that is the change's, with the rule that says so.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct IntroducedError {
    path: String,
    line: u32,
    message: String,
    code: Option<String>,
    #[serde(flatten)]
    rule: Rule,
}

/// Why an error is the change's: it is on a line the change touched, or at a use of a name it
/// changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "IntroducedRule"))]
#[serde(tag = "rule", rename_all = "lowercase")]
pub(super) enum Rule {
    Changed,
    Use { name: String },
}

/// The problems of every server that checked a file, in the order they came, each said once:
/// a linter and the server can say the same.
fn merged(all: Vec<nit_lsp::Problem>) -> Vec<nit_lsp::Problem> {
    let mut out: Vec<nit_lsp::Problem> = Vec::new();
    for p in all {
        let said = out
            .iter()
            .any(|o| o.path == p.path && o.line == p.line && o.message == p.message);
        if !said {
            out.push(p);
        }
    }
    out
}

/// The servers' notes, then the others.
fn said(servers: &[ServerNote], others: Vec<String>) -> Vec<String> {
    servers
        .iter()
        .map(ToString::to_string)
        .chain(others)
        .collect()
}

/// The errors that are the change's, each with the rule that says so: on a line it touched
/// (`changed`), or at a use of a name it changed (`use`, with the name); and how many weren't.
fn attributed(
    all: Vec<nit_lsp::Problem>,
    added: &HashMap<String, std::collections::HashSet<u32>>,
    uses: &HashMap<(String, u32), String>,
) -> (Vec<IntroducedError>, usize) {
    let (mut errors, mut other) = (Vec::new(), 0);
    for p in all {
        let rule = if added.get(&p.path).is_some_and(|a| a.contains(&p.line)) {
            Rule::Changed
        } else if let Some(name) = uses.get(&(p.path.clone(), p.line)) {
            Rule::Use { name: name.clone() }
        } else {
            other += 1;
            continue;
        };
        errors.push(IntroducedError {
            path: p.path,
            line: p.line,
            message: p.message,
            code: p.code,
            rule,
        });
    }
    (errors, other)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use nit_lsp::{Adapter, Command, Connect, Connection, Lsp};

    use super::*;

    fn problem(path: &str, line: u32, message: &str, code: Option<&str>) -> nit_lsp::Problem {
        nit_lsp::Problem {
            path: path.into(),
            line,
            message: message.into(),
            code: code.map(Into::into),
        }
    }

    /// An error is the change's on a line it touched or at a use of a name it changed, and no
    /// other; each says which rule made it so.
    #[test]
    fn only_errors_on_changed_lines_or_at_uses_of_what_changed_are_the_changes() {
        let added = HashMap::from([("src/total.ts".to_owned(), [1u32].into_iter().collect())]);
        let uses = HashMap::from([(("src/use.ts".to_owned(), 2), "total".to_owned())]);
        let (errors, other) = attributed(
            vec![
                problem("src/total.ts", 1, "Bad.", None),
                problem(
                    "src/use.ts",
                    2,
                    "Expected 2 arguments, but got 1.",
                    Some("2554"),
                ),
                problem("src/use.ts", 3, "Older.", Some("2322")),
            ],
            &added,
            &uses,
        );
        assert_eq!(
            json!(errors),
            json!([
                {"path": "src/total.ts", "line": 1, "message": "Bad.", "code": null, "rule": "changed"},
                {"path": "src/use.ts", "line": 2, "message": "Expected 2 arguments, but got 1.", "code": "2554", "rule": "use", "name": "total"},
            ])
        );
        assert_eq!(other, 1);
    }

    /// An import that doesn't resolve is the checkout's packages, not the change.
    #[test]
    fn imports_that_dont_resolve_are_told_apart() {
        assert!(unresolved(&problem(
            "a.ts",
            1,
            "Cannot find module 'zod'.",
            Some("2307")
        )));
        assert!(unresolved(&problem(
            "a.rs",
            1,
            "unresolved import `serde`",
            Some("E0432")
        )));
        assert!(!unresolved(&problem(
            "a.ts",
            1,
            "Expected 2 arguments, but got 1.",
            Some("2554")
        )));
    }

    /// A server found at `program`, whose starts are counted and which never answers.
    fn server(
        adapter: &Adapter,
        root: &Path,
        program: &'static str,
    ) -> (Arc<Lsp>, Arc<AtomicUsize>) {
        // `find` is a plain function and runs on a blocking thread: the program is kept by root,
        // which each test has its own of.
        static PROGRAMS: std::sync::LazyLock<Mutex<HashMap<std::path::PathBuf, &'static str>>> =
            std::sync::LazyLock::new(Mutex::default);
        // `Lsp` asks `find` with its root made canonical.
        let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        PROGRAMS.lock().unwrap().insert(key, program);
        let adapter = Adapter {
            find: |root| {
                Some(Command {
                    program: (*PROGRAMS.lock().unwrap().get(root)?).into(),
                    args: vec![],
                    version_arg: "--version",
                    env: Vec::new(),
                })
            },
            ..*adapter
        };
        let starts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&starts);
        let connect: Connect = Arc::new(move |_: &Command, _: &Path| {
            counted.fetch_add(1, Ordering::SeqCst);
            let (client_out, server_in) = tokio::io::duplex(1 << 16);
            let (server_out, client_in) = tokio::io::duplex(1 << 16);
            // Kept open and silent: the server is still loading.
            std::mem::forget((server_in, server_out));
            Ok(Connection {
                reader: Box::new(client_in),
                writer: Box::new(client_out),
                guard: Box::new(()),
            })
        });
        let lsp = Lsp::with_connect(adapter, root, connect)
            .reading_head(Arc::new(|_| Box::pin(async { "head".to_owned() })));
        (Arc::new(lsp), starts)
    }

    async fn started(starts: &AtomicUsize) -> usize {
        for _ in 0..40 {
            if starts.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        starts.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn an_agents_question_starts_an_installed_server_that_runs_nothing_of_the_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (ts, starts) = server(&nit_lsp::typescript(), dir.path(), "/bin/cat");
        let (on, mine) = (vec!["go".to_owned()], Mutex::new(BTreeSet::new()));
        let paths = ["src/a.ts".to_owned()];
        let notes = said(
            &for_agent(&[Arc::clone(&ts)], &paths, &on, &mine, true, &lineup()).await,
            Vec::new(),
        );
        assert_eq!(started(&starts).await, 1);
        assert!(lock(&mine).contains("typescript"));
        assert_eq!(
            notes,
            ["TypeScript server is loading this project for the agent, so this is nit's own reading: types and exact callers once it has loaded. Ask again."]
        );
        // The repository's own switches are the reviewer's: untouched.
        assert_eq!(on, ["go"]);
        // A question about a file it doesn't serve starts nothing more.
        let other = said(
            &for_agent(&[ts], &["a.py".to_owned()], &on, &mine, true, &lineup()).await,
            Vec::new(),
        );
        assert!(other.is_empty(), "{other:?}");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_server_that_runs_the_branchs_build_files_is_never_started_for_an_agent() {
        let dir = tempfile::tempdir().unwrap();
        let (rust, starts) = server(&nit_lsp::rust(), dir.path(), "/bin/cat");
        let mine = Mutex::new(BTreeSet::new());
        let notes = said(
            &for_agent(
                &[rust],
                &["src/lib.rs".to_owned()],
                &[],
                &mine,
                true,
                &lineup(),
            )
            .await,
            Vec::new(),
        );
        assert_eq!(started(&starts).await, 0);
        assert!(lock(&mine).is_empty());
        let [note] = notes.as_slice() else {
            panic!("{notes:?}")
        };
        assert!(
            note.starts_with("Rust server is installed and off for this repository, so this is nit's own reading. ")
                && note.contains("rust-analyzer runs Cargo")
                && note.ends_with("Turn it on in Settings → Languages for exact answers."),
            "{note}"
        );
    }

    /// `my-ts`, running `program`, chosen for TypeScript.
    fn chosen(program: &str) -> Lineup {
        let text = format!("[language-servers.my-ts]\ncommand = [\"{program}\"]\nextensions = {{ ts = \"typescript\" }}\n\n[languages.typescript]\nserver = \"my-ts\"\n");
        Lineup::of(
            &nit_app::conf::file::read(&text, &nit_app::conf::file::Loaded::default()).config,
        )
    }

    /// No language's server chosen: nit's choice for each.
    fn lineup() -> Lineup {
        Lineup::of(&nit_app::conf::settings::Config::default())
    }

    /// One declared in config.toml for `ts` files, whose program is `program`.
    fn yours(root: &Path, program: &str) -> Arc<Lsp> {
        let languages = [("ts".to_owned(), "typescript".to_owned())].into();
        let command = [program.to_owned()];
        let mine =
            nit_lsp::Declared::new("my-ts", "", &command, &languages, &serde_json::Map::new());
        Arc::new(Lsp::new(mine.unwrap(), root))
    }

    #[tokio::test]
    async fn a_server_you_declared_is_never_started_for_an_agent_nor_run_for_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let mine = Mutex::new(BTreeSet::new());
        let (paths, server) = (["a.ts".to_owned()], yours(dir.path(), "/bin/cat"));
        let notes = said(
            &for_agent(
                &[Arc::clone(&server)],
                &paths,
                &[],
                &mine,
                true,
                &chosen("/bin/cat"),
            )
            .await,
            Vec::new(),
        );
        assert!(lock(&mine).is_empty());
        assert!(
            notes[0].contains("You added this server in config.toml"),
            "{notes:?}"
        );
        assert_eq!(server.status().await.phase, nit_lsp::Phase::Idle);
        assert_eq!(server.status().await.version, None);
    }

    #[tokio::test]
    async fn only_the_server_chosen_for_a_language_keeps_an_agent_from_starting_another() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, on) = (["a.ts".to_owned()], ["my-ts".to_owned()]);
        // Yours on and chosen answers, or (not there) leaves the file to nit's own reading: nit's
        // TypeScript server isn't the language's, so it isn't started. Not chosen, yours answers
        // nothing, and nit's is.
        for (program, lineup, others) in [
            ("/bin/cat", chosen("/bin/cat"), 0),
            ("/no/such/server", chosen("/no/such/server"), 0),
            ("/bin/cat", lineup(), 1),
        ] {
            let mine = Mutex::new(BTreeSet::new());
            let (ts, starts) = server(&nit_lsp::typescript(), dir.path(), "/bin/cat");
            let servers = [yours(dir.path(), program), ts];
            let notes = said(
                &for_agent(&servers, &paths, &on, &mine, true, &lineup).await,
                Vec::new(),
            );
            assert_eq!(notes.len(), others, "{program}: {notes:?}");
            assert_eq!(lock(&mine).len(), others);
            if others > 0 {
                assert_eq!(started(&starts).await, others);
            }
        }
    }

    #[tokio::test]
    async fn with_the_setting_off_or_a_program_in_the_checkout_nothing_starts() {
        let dir = tempfile::tempdir().unwrap();
        let mine = Mutex::new(BTreeSet::new());
        let paths = ["src/a.ts".to_owned()];
        let (ts, starts) = server(&nit_lsp::typescript(), dir.path(), "/bin/cat");
        let notes = said(
            &for_agent(&[ts], &paths, &[], &mine, false, &lineup()).await,
            Vec::new(),
        );
        assert_eq!(started(&starts).await, 0);
        assert_eq!(
            notes,
            ["TypeScript server is installed and off for this repository, so this is nit's own reading. Turn it on in Settings → Languages, or let agents start it in Settings → MCP, for exact answers."]
        );
        let inside = dir.path().join("node_modules/.bin/tsc");
        std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
        std::fs::write(&inside, "").unwrap();
        let program: &'static str =
            Box::leak(inside.to_string_lossy().into_owned().into_boxed_str());
        let (ts, starts) = server(&nit_lsp::typescript(), dir.path(), program);
        let notes = said(
            &for_agent(&[ts], &paths, &[], &mine, true, &lineup()).await,
            Vec::new(),
        );
        assert_eq!(started(&starts).await, 0);
        assert!(
            notes[0].contains("It runs node_modules/.bin/tsc from this checkout."),
            "{notes:?}"
        );
    }

    /// When the errors can't be judged, the answer says why and how to fix it, in camelCase.
    #[test]
    fn an_answer_that_cant_tell_says_why() {
        let not_installed = Introduced::NotInstalled {
            cant_tell: "can't tell".into(),
            reason: "Packages aren't installed.".into(),
            install: "pnpm install".into(),
        };
        assert_eq!(
            json!(not_installed),
            json!({"cantTell": "can't tell", "reason": "Packages aren't installed.", "install": "pnpm install"})
        );
        let judged = Introduced::Judged {
            errors: Vec::new(),
            other: 1,
            unanswered: vec!["a.ts".into()],
            answered: 2,
            notes: Vec::new(),
        };
        assert_eq!(
            json!(judged),
            json!({"errors": [], "other": 1, "unanswered": ["a.ts"], "answered": 2, "notes": []})
        );
    }
}

#[cfg(test)]
mod answering_tests {
    use std::path::Path;
    use std::sync::Arc;

    use nit_lsp::{Command, Connect, Connection, Lsp};
    use serde_json::{json, Value};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    use super::{introduced, ConfigFile};
    use crate::server::state::for_tests;

    /// A linter that says `message` of the first line of each file it opens, and nothing else.
    fn linter(message: &'static str) -> Connect {
        Arc::new(move |_: &Command, _: &Path| {
            let (client_out, server_in) = tokio::io::duplex(1 << 16);
            let (mut server_out, client_in) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move {
                let mut reader = BufReader::new(server_in);
                loop {
                    let mut size = 0;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let line = line.trim();
                        if line.is_empty() {
                            break;
                        }
                        if let Some(n) = line.strip_prefix("Content-Length: ") {
                            size = n.parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0; size];
                    if reader.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let said = match asked["method"].as_str() {
                        Some("initialize") => {
                            json!({"id": asked["id"], "result": {"capabilities": {"textDocumentSync": 1}}})
                        }
                        Some("textDocument/didOpen") => json!({
                            "method": "textDocument/publishDiagnostics",
                            "params": {
                                "uri": asked["params"]["textDocument"]["uri"],
                                "version": asked["params"]["textDocument"]["version"],
                                "diagnostics": [{
                                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                                    "severity": 1, "message": message, "source": "oxc",
                                }],
                            },
                        }),
                        Some(_) if asked.get("id").is_some() => {
                            json!({"id": asked["id"], "result": null})
                        }
                        _ => continue,
                    };
                    let mut said = said;
                    said["jsonrpc"] = "2.0".into();
                    let text = said.to_string();
                    let frame = format!("Content-Length: {}\r\n\r\n{text}", text.len());
                    if server_out.write_all(frame.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
            Ok(Connection {
                reader: Box::new(client_in),
                writer: Box::new(client_out),
                guard: Box::new(()),
            })
        })
    }

    /// config.toml is the process's own in tests: one of these tests writes it at a time.
    static CONFIG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A review of a repository whose `a.ts` changed, with config.toml saying `config` (`{repo}`
    /// is its key); what config.toml said before is put back once the guard goes.
    async fn review(dir: &Path, config: &str) -> (crate::server::Shared, impl Drop) {
        let root = dir.join("repo");
        std::fs::create_dir(&root).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "t"],
        ] {
            nit_repo::git::run(&root, args).await;
        }
        std::fs::write(root.join("a.ts"), "export const a = 1;\n").unwrap();
        nit_repo::git::run(&root, ["add", "."]).await;
        nit_repo::git::run(&root, ["commit", "-qm", "a"]).await;
        std::fs::write(root.join("a.ts"), "export const a = 2;\n").unwrap();
        let s = for_tests(&root, dir).await;
        let file = ConfigFile::shared();
        let before = std::fs::read_to_string(file.path()).unwrap_or_default();
        let repo = Value::from(s.repo.as_str()).to_string();
        std::fs::create_dir_all(file.path().parent().unwrap()).unwrap();
        let text = format!("[ai]\nstart-language-servers = false\n\n{config}");
        std::fs::write(file.path(), text.replace("{repo}", &repo)).unwrap();
        file.refresh();
        (s, PutBack(before))
    }

    struct PutBack(String);

    impl Drop for PutBack {
        fn drop(&mut self) {
            let file = ConfigFile::shared();
            let _ = std::fs::write(file.path(), &self.0);
            file.refresh();
        }
    }

    #[tokio::test]
    async fn a_linter_runs_beside_the_server_its_problems_show_it_answers_nothing_else_and_off_stops_it(
    ) {
        let _one = CONFIG.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let (s, _back) = review(dir.path(), "[language-servers.oxc]\ncommand = [\"/bin/cat\"]\nextensions = { ts = \"typescript\" }\n\n[languages.typescript]\nlinters = [\"oxc\"]\n\n[repo.{repo}]\nlanguage-servers = [\"oxc\"]\n").await;
        let root = s.root.clone();
        let file = ConfigFile::shared();
        let declared = file.get().config.declared_servers().remove(0);
        let oxc = Arc::new(Lsp::with_connect(declared, &root, linter("Unused a.")));
        s.intel.keep(&oxc);

        assert!(
            s.server_for("a.ts").await.is_none(),
            "a linter that is on never answers a definition"
        );
        let linters = s.linters_for("a.ts").await;
        assert_eq!(linters.iter().map(|l| l.id()).collect::<Vec<_>>(), ["oxc"]);

        let found = introduced(&s).await;
        assert_eq!(
            found["errors"],
            json!([{"path": "a.ts", "line": 1, "message": "Unused a.", "code": null, "rule": "changed"}]),
            "{found}"
        );
        assert_eq!(oxc.status().await.phase, nit_lsp::Phase::Ready);

        s.set_intel("oxc", Some(false)).await.unwrap();
        assert_eq!(oxc.status().await.phase, nit_lsp::Phase::Idle, "stopped");
        assert!(s.linters_for("a.ts").await.is_empty());
    }

    #[tokio::test]
    async fn a_default_turns_a_server_on_unless_it_runs_the_branchs_code_or_the_repository_says_otherwise(
    ) {
        let _one = CONFIG.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let (s, _back) = review(dir.path(), "[languages.go]\non = true\n\n[languages.python]\non = true\n\n[languages.rust]\non = true\n\n[repo.{repo}]\nlanguage-servers-off = [\"python\"]\n").await;
        let on = s.intel_on().await;
        assert!(
            on.contains(&"go".to_owned()),
            "runs nothing of the branch's: {on:?}"
        );
        assert!(
            !on.contains(&"python".to_owned()),
            "turned off here: {on:?}"
        );
        assert!(
            !on.contains(&"rust".to_owned()),
            "runs build scripts: {on:?}"
        );
        assert!(s.held_back("rust").await.is_some());
        assert!(s.held_back("go").await.is_none());

        // Turned on here, it starts though it runs the branch's code; back to the default, it waits.
        s.set_intel("rust", Some(true)).await.unwrap();
        assert!(s.intel_on().await.contains(&"rust".to_owned()));
        s.set_intel("rust", None).await.unwrap();
        assert!(!s.intel_on().await.contains(&"rust".to_owned()));
        s.set_intel("python", None).await.unwrap();
        assert!(s.intel_on().await.contains(&"python".to_owned()));
        let repo = ConfigFile::shared().get().config.repo.get(&s.repo).cloned();
        assert!(
            repo.is_none_or(|r| r.language_servers.is_empty() && r.language_servers_off.is_empty())
        );
    }

    #[tokio::test]
    async fn a_server_an_agent_started_is_listed_as_the_agents_and_off_for_the_repository() {
        let _one = CONFIG.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let (s, _back) = review(dir.path(), "").await;
        nit_app::sync::lock(&s.agent_intel).insert("typescript".to_owned());

        let config = ConfigFile::shared().get().config.clone();
        let listed = json!(super::super::languages::listing(&config, Some(&s)).await);
        let languages = listed["languages"].as_array().unwrap();
        let ts = languages.iter().find(|l| l["id"] == "typescript").unwrap();
        assert_eq!(ts["answering"]["enabled"], false, "{ts}");
        assert_eq!(ts["answering"]["forAgent"], true, "{ts}");
    }

    #[tokio::test]
    async fn the_server_chosen_for_a_language_answers_instead_of_nits_own_while_both_are_on() {
        let _one = CONFIG.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let yours = "[language-servers.tsgo]\ncommand = [\"/bin/cat\"]\nextensions = { ts = \"typescript\" }\n\n[repo.{repo}]\nlanguage-servers = [\"typescript\", \"tsgo\"]\n";
        let (s, _back) = review(dir.path(), yours).await;
        let answering = async || s.server_for("a.ts").await.map(|l| l.id().to_owned());
        assert_ne!(answering().await.as_deref(), Some("tsgo"), "nit's choice");
        let file = ConfigFile::shared();
        let text = std::fs::read_to_string(file.path()).unwrap();
        std::fs::write(
            file.path(),
            format!("{text}\n[languages.typescript]\nserver = \"tsgo\"\n"),
        )
        .unwrap();
        file.refresh();
        assert_eq!(answering().await.as_deref(), Some("tsgo"));
        assert!(s.linters_for("a.ts").await.is_empty());
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    /// `/api/intel/status`, as the status line and Settings read it.
    #[test]
    fn a_server_is_listed_with_its_state_in_camel_case_and_nits_own_reading_with_its_files() {
        let mut server = own_reading();
        server.id = "typescript".into();
        server.name = "TypeScript".into();
        server.source = Source::Lsp;
        server.languages = vec!["ts".into()];
        server.state = ProviderState::of(&nit_lsp::Phase::NotInstalled);
        server.extensions = None;
        server.note = None;
        server.install = Some("npm i -g typescript-language-server".into());
        let status = IntelStatus {
            providers: vec![server],
            file: Some(AnsweredFile {
                path: "a.ts".into(),
                provider: Some(OWN_READING.into()),
                language: Some("typescript".into()),
            }),
        };
        assert_eq!(
            json!(status),
            json!({
                "providers": [{
                    "id": "typescript", "name": "TypeScript", "program": null, "source": "lsp",
                    "languages": ["ts"], "state": "not-installed", "enabled": true,
                    "forAgent": false, "inUse": true, "version": null, "note": null,
                    "install": "npm i -g typescript-language-server", "installFailed": null,
                    "caution": null, "warning": null,
                }],
                "file": {"path": "a.ts", "provider": "tree-sitter", "language": "typescript"},
            })
        );
        let own = json!(own_reading());
        assert_eq!(
            (&own["id"], &own["source"], &own["state"]),
            (
                &json!("tree-sitter"),
                &json!("tree-sitter"),
                &json!("ready")
            )
        );
        assert!(own["extensions"]["rust"]
            .as_array()
            .is_some_and(|e| e.contains(&json!("rs"))));
    }
}
