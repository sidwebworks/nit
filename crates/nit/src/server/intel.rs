//! The language servers a repository can turn on, and which one answers for a file.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{fail, internal, ok, q, ApiResult, Q};
use super::state::{AppState, Shared};
use nit_ai::guidelines::changed_paths;
use nit_app::conf::ConfigFile;
use nit_app::sync::lock;
use nit_app::term;
use nit_repo::packages::{self, Problem};
use nit_repo::{categories, git};

/// How long the repository's own languages are kept before its files are listed again.
const OWN_LANGUAGES_FOR: Duration = Duration::from_secs(30);

/// The file extensions of the repository's own code: tracked files that aren't tests (or their
/// fixtures), generated or docs, by your patterns and by name and place. Listing and sorting
/// every file is slow in a large repository and asked on every file you open, so the answer is
/// kept for half a minute; a new language or pattern shows up after that.
async fn own_extensions(root: &Path) -> Arc<BTreeSet<String>> {
    type Kept = HashMap<PathBuf, (Instant, Arc<BTreeSet<String>>)>;
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    if let Some((at, kept)) = lock(&KEPT).get_or_insert_with(HashMap::new).get(root) {
        if at.elapsed() < OWN_LANGUAGES_FOR {
            return Arc::clone(kept);
        }
    }
    let patterns = categories::Yours::new(&ConfigFile::shared().get().config.files);
    let extensions: BTreeSet<String> = git::ls_files(root)
        .await
        .iter()
        .filter(|f| categories::is_source(f, &patterns))
        .filter_map(|f| Some(Path::new(f).extension()?.to_str()?.to_owned()))
        .collect();
    let extensions = Arc::new(extensions);
    lock(&KEPT)
        .get_or_insert_with(HashMap::new)
        .insert(root.to_owned(), (Instant::now(), Arc::clone(&extensions)));
    extensions
}

/// What answers go to definition, references and hover: each provider, its state, and (with
/// `path`) which one answers for that file. Only reports: it never starts a language server.
/// A server that is installed but not turned on for the repository is `disabled`.
pub(super) async fn intel_status(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    use nit_lsp::Phase;
    let on = s.intel_on();
    let mut providers = Vec::new();
    let mut answering = None;
    let path = q(&query, "path");
    // Settings lists every server nit has (`all=1`); the outline's popover, this repository's.
    let all = q(&query, "all") == "1";
    let own = own_extensions(&s.root).await;
    let changed = changed_paths(&s.patch(false).await);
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
        // Only now: the status looks for the server's program, and asks its version once.
        let lsp = server.status().await;
        let state = match &lsp.phase {
            phase if !phase.has_program() => phase.word(),
            _ if !enabled && !agent => "disabled",
            phase => phase.word(),
        };
        let there = lsp.phase.has_program() && !matches!(lsp.phase, Phase::Off(_));
        let usable = (enabled || agent) && there;
        if answering.is_none() && usable && !path.is_empty() && server.serves(path) {
            answering = Some(lsp.id.clone());
        }
        let program = lsp
            .program
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned());
        providers.push(json!({
            "id": lsp.id,
            "name": lsp.name,
            "program": program,
            "source": "lsp",
            "languages": lsp.extensions,
            "state": state,
            "enabled": enabled,
            "forAgent": agent,
            "inUse": enabled || agent || in_use,
            "version": lsp.version,
            "note": lsp.note,
            "install": lsp.install,
            "installFailed": lsp.install_failed,
            "caution": lsp.caution,
            "warning": problem.as_ref().filter(|_| lsp.id == TYPESCRIPT).map(|p| p.warning),
        }));
    }
    providers.push(own_reading());
    let file = (!path.is_empty()).then(|| {
        let provider =
            answering.or_else(|| nit_core::Lang::from_path(path).map(|_| "tree-sitter".to_owned()));
        json!({"path": path, "provider": provider})
    });
    ok(json!({"providers": providers, "file": file}))
}

/// nit's own reading of the code, in every language it has a grammar for: the same for every
/// repository, so nit's own Settings lists it too, with no review open (`daemon/settings.rs`).
#[must_use]
pub fn own_reading() -> Value {
    json!({
        "id": "tree-sitter",
        "name": "Syntax",
        "program": null,
        "source": "tree-sitter",
        "languages": nit_core::Lang::ALL.iter().map(|l| l.name()).collect::<Vec<_>>(),
        "state": "ready",
        "enabled": true,
        "version": null,
        "note": "Always on: nit's own reading of the code. Turn a language server on for this repository for exact answers.",
        "install": null,
    })
}

/// What an agent's question does with the language servers for `paths` (the file it asks about,
/// or the change's files): one that is installed, off for the repository and runs nothing of the
/// branch (no `caution`, no program inside the checkout at `root`) is started for this review
/// when `auto` allows, and kept in `mine`; it is never turned on in the reviewer's config (`on`).
/// One that would run the branch's build files, or that you declared, is never started this way.
/// Gives a line for each server the answer comes without: still loading, or off and why.
pub(super) async fn for_agent(
    servers: &[Arc<nit_lsp::Lsp>],
    root: &Path,
    paths: &[String],
    on: &[String],
    mine: &Mutex<BTreeSet<String>>,
    auto: bool,
) -> Vec<String> {
    use nit_lsp::Phase;
    let mut notes = Vec::new();
    // Yours and nit's own can serve the same files: what one that is on answers needs no other.
    let mut answering = Vec::new();
    for server in servers.iter().filter(|l| on.iter().any(|o| o == l.id())) {
        if server.usable().await {
            answering.push(server);
        }
    }
    let unanswered = |p: &&String| !answering.iter().any(|l| l.serves(p));
    for server in servers {
        let id = server.id();
        if on.iter().any(|o| o == id) || !paths.iter().filter(unanswered).any(|p| server.serves(p))
        {
            continue;
        }
        let status = server.status().await;
        if !status.phase.has_program() {
            continue;
        }
        let name = status.name;
        let off = format!(
            "{name} server is installed and off for this repository, so this is nit's own reading."
        );
        if !lock(mine).contains(id) {
            let root = git::real_of(root);
            let inside = status.program.as_deref().and_then(|p| {
                git::real_of(p)
                    .strip_prefix(&root)
                    .ok()
                    .map(Path::to_path_buf)
            });
            let why = status
                .caution
                .map(str::to_owned)
                .or_else(|| inside.map(|p| format!("It runs {} from this checkout.", p.display())));
            if let Some(why) = why {
                notes.push(format!(
                    "{off} {why} Turn it on in Settings → Languages for exact answers."
                ));
                continue;
            }
            if !auto {
                notes.push(format!("{off} Turn it on in Settings → Languages, or let agents start it in Settings → MCP, for exact answers."));
                continue;
            }
            lock(mine).insert(id.to_owned());
            // The start runs on in the background; the question doesn't wait for it.
            let _ = server.start(Duration::ZERO).await;
        }
        match server.status().await.phase {
            Phase::Ready => {}
            Phase::Off(why) => notes.push(format!(
                "{name} server is off for this review ({why}), so this is nit's own reading."
            )),
            _ => notes.push(format!(
                "{name} server is loading this project for the agent, so this is nit's own reading: types and exact callers once it has loaded. Ask again."
            )),
        }
    }
    notes
}

/// The language server that reads a checkout's JavaScript packages.
const TYPESCRIPT: &str = "typescript";

/// What is wrong with the checkout's packages for the TypeScript server's types (none installed,
/// or the main clone's while the review changes them), when that server answers for `path`.
pub(super) async fn packages_for(s: &AppState, path: &str) -> Option<Problem> {
    s.server_for(path).await.filter(|l| l.id() == TYPESCRIPT)?;
    packages::problem(&s.root, &changed_paths(&s.patch(false).await))
}

/// Installs the checkout's own packages, then restarts the TypeScript server to read them.
pub(super) async fn install_packages(State(s): State<Shared>) -> ApiResult {
    let Some(problem) = packages::problem(&s.root, &changed_paths(&s.patch(false).await)) else {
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
    id: String,
    on: bool,
}

/// Turns a language server on or off for this repository. Off stops it; on starts it at the next
/// question about a file it serves.
pub(super) async fn intel_switch(
    State(s): State<Shared>,
    Json(body): Json<IntelSwitch>,
) -> ApiResult {
    if !s.intel.now().iter().any(|l| l.id() == body.id) {
        return Err(fail(400, "no such language server"));
    }
    s.set_intel(&body.id, body.on).await.map_err(internal)?;
    ok(json!({"enabled": s.intel_on()}))
}

#[derive(Deserialize)]
pub(super) struct IntelInstall {
    id: String,
}

/// Installs a language server on this machine, with nit's own command for it: the page names the
/// server and never the command. Answers once it has started; the status says how it goes.
pub(super) async fn intel_install(
    State(s): State<Shared>,
    Json(body): Json<IntelInstall>,
) -> ApiResult {
    let servers = s.intel.now();
    let server = servers.iter().find(|l| l.id() == body.id);
    let server = server.ok_or_else(|| fail(400, "no such language server"))?;
    let name = server.id().to_owned();
    let ended = move |failed: Option<&str>| match failed {
        None => term::log(&format!("↓ Installed the {name} language server"), &[]),
        Some(why) => term::log(
            &format!("↓ The {name} language server didn't install"),
            &[why.to_owned()],
        ),
    };
    if server.install(ended).map_err(|why| fail(400, why))? {
        term::log(
            &format!("↓ Installing the {} language server", body.id),
            &[],
        );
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

/// `GET /api/introduced`: the errors the change introduces, for the diff's gutter and the file
/// list, as [`introduced`] gives them to an agent.
pub(super) async fn introduced_route(State(s): State<Shared>) -> ApiResult {
    ok(introduced(&s).await)
}

/// The errors this change introduces, as the language servers see them: in the changed files and
/// the files that use what changed, only those on a line the change touched (`changed`) or at a
/// use of a changed name (`use`). `cantTell` when the checkout can't be judged (its packages
/// aren't installed, or most errors are unresolved imports); `notes` for servers loading or off.
pub(crate) async fn introduced(s: &AppState) -> Value {
    let patch = s.patch(false).await;
    let files = nit_code::patch::parse(&patch);
    let changed = changed_paths(&patch);
    // Judged first, before anything starts: without its packages a checkout's errors are the
    // setup's, and an answer from them would blame the author.
    if let Some(problem) = packages::problem(&s.root, &changed) {
        let reason = problem.warning.trim_end_matches('.').to_owned() + ".";
        return json!({
            "cantTell": format!(
                "can't tell which errors are the change's: {reason} Install them with `{}`, then ask again.",
                problem.install
            ),
            "reason": reason,
            "install": problem.install,
        });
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
    let auto = ConfigFile::shared().get().config.ai.start_language_servers;
    let on = s.intel_on();
    let mut notes = for_agent(&s.intel.now(), &s.root, &asked, &on, &s.agent_intel, auto).await;
    let mut by_server: Vec<(Arc<nit_lsp::Lsp>, Vec<String>)> = Vec::new();
    for path in &asked {
        let Some(server) = s.server_for(path).await else {
            continue;
        };
        match by_server.iter_mut().find(|(l, _)| l.id() == server.id()) {
            Some((_, paths)) => paths.push(path.clone()),
            None => by_server.push((server, vec![path.clone()])),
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
    let broken = all.iter().filter(|p| unresolved(p)).count();
    if broken >= MOST_UNRESOLVED || (broken > 0 && broken * 2 > all.len()) {
        return json!({
            "cantTell": format!("can't tell which errors are the change's: {broken} of {} errors are imports that don't resolve, so this checkout's packages aren't all here. Install them (the page's packages card, or the project's install) and ask again.", all.len()),
            "reason": format!("{broken} of {} errors are imports that don't resolve: the packages aren't all installed.", all.len()),
            "notes": notes,
        });
    }
    // A server that answered isn't loading for this question, whatever it said when it started.
    if sent > 0 {
        notes.retain(|n| !n.contains("is loading this project"));
    }
    let (errors, other) = attributed(all, &added, &uses);
    json!({
        "errors": errors,
        "other": other,
        "unanswered": unanswered,
        "answered": sent.saturating_sub(unanswered.len()),
        "notes": notes,
    })
}

/// The errors that are the change's, each with the rule that says so: on a line it touched
/// (`changed`), or at a use of a name it changed (`use`, with the name); and how many weren't.
fn attributed(
    all: Vec<nit_lsp::Problem>,
    added: &HashMap<String, std::collections::HashSet<u32>>,
    uses: &HashMap<(String, u32), String>,
) -> (Vec<Value>, usize) {
    let (mut errors, mut other) = (Vec::new(), 0);
    for p in all {
        let rule = if added.get(&p.path).is_some_and(|a| a.contains(&p.line)) {
            json!({"rule": "changed"})
        } else if let Some(name) = uses.get(&(p.path.clone(), p.line)) {
            json!({"rule": "use", "name": name})
        } else {
            other += 1;
            continue;
        };
        let mut row = json!({"path": p.path, "line": p.line, "message": p.message, "code": p.code});
        if let (Some(row), Some(rule)) = (row.as_object_mut(), rule.as_object()) {
            row.extend(rule.clone());
        }
        errors.push(row);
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
        let rules: Vec<(&str, &str)> = errors
            .iter()
            .map(|e| (e["path"].as_str().unwrap(), e["rule"].as_str().unwrap()))
            .collect();
        assert_eq!(rules, [("src/total.ts", "changed"), ("src/use.ts", "use")]);
        assert_eq!(errors[1]["name"], "total");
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
        thread_local! {
            // Each test runs on its own thread, and `find` is a plain function.
            static PROGRAM: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
        }
        PROGRAM.set(program);
        let adapter = Adapter {
            find: |_| {
                vec![Command {
                    program: PROGRAM.get().into(),
                    args: vec![],
                    version_arg: "--version",
                    env: Vec::new(),
                }]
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
        let notes = for_agent(&[Arc::clone(&ts)], dir.path(), &paths, &on, &mine, true).await;
        assert_eq!(started(&starts).await, 1);
        assert!(lock(&mine).contains("typescript"));
        assert_eq!(
            notes,
            ["TypeScript server is loading this project for the agent, so this is nit's own reading: types and exact callers once it has loaded. Ask again."]
        );
        // The repository's own switches are the reviewer's: untouched.
        assert_eq!(on, ["go"]);
        // A question about a file it doesn't serve starts nothing more.
        let other = for_agent(&[ts], dir.path(), &["a.py".to_owned()], &on, &mine, true).await;
        assert!(other.is_empty(), "{other:?}");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_server_that_runs_the_branchs_build_files_is_never_started_for_an_agent() {
        let dir = tempfile::tempdir().unwrap();
        let (rust, starts) = server(&nit_lsp::rust(), dir.path(), "/bin/cat");
        let mine = Mutex::new(BTreeSet::new());
        let notes = for_agent(
            &[rust],
            dir.path(),
            &["src/lib.rs".to_owned()],
            &[],
            &mine,
            true,
        )
        .await;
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
        let notes = for_agent(&[Arc::clone(&server)], dir.path(), &paths, &[], &mine, true).await;
        assert!(lock(&mine).is_empty());
        assert!(
            notes[0].contains("You added this server in config.toml"),
            "{notes:?}"
        );
        assert_eq!(server.status().await.phase, nit_lsp::Phase::Idle);
        assert_eq!(server.status().await.version, None);
    }

    #[tokio::test]
    async fn a_server_that_is_on_and_there_leaves_an_agent_no_other_to_start() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, on) = (["a.ts".to_owned()], ["my-ts".to_owned()]);
        for (program, others) in [("/bin/cat", 0), ("/no/such/server", 1)] {
            let mine = Mutex::new(BTreeSet::new());
            let (ts, starts) = server(&nit_lsp::typescript(), dir.path(), "/bin/cat");
            let servers = [yours(dir.path(), program), ts];
            let notes = for_agent(&servers, dir.path(), &paths, &on, &mine, true).await;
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
        let notes = for_agent(&[ts], dir.path(), &paths, &[], &mine, false).await;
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
        let notes = for_agent(&[ts], dir.path(), &paths, &[], &mine, true).await;
        assert_eq!(started(&starts).await, 0);
        assert!(
            notes[0].contains("It runs node_modules/.bin/tsc from this checkout."),
            "{notes:?}"
        );
    }
}
