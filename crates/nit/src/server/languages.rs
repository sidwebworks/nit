//! Settings → Languages: every language nit reads, each one's server (nit's choice, another nit
//! knows, or one of yours), whether it starts in every repository, its linters, and your own
//! servers. Everything here is yours, in config.toml: a repository decides only which are on or
//! off for it, over the default (`intel.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::api::{fail, internal, ok, ApiResult};
use super::intel::{describe, own_extensions, IntelProvider};
use super::settings::Scope;
use super::state::Shared;
use nit_app::conf::file::ConfigFile;
use nit_app::conf::languages::{self, Changes, Entry};
use nit_app::conf::page::set_all;
use nit_app::conf::settings::{Config, LanguageServer};
use nit_repo::packages;

/// The list as it stands for a review's repository.
pub(super) fn routes() -> Router<Shared> {
    Router::new().route(
        "/language-servers",
        get(|State(s): State<Shared>| async move {
            ok(listing(&ConfigFile::shared().get().config, Some(&s)).await)
        }),
    )
}

/// The list with no repository: what you chose, and no server running. Settings with no review.
pub(crate) async fn mine() -> ApiResult {
    ok(listing(&ConfigFile::shared().get().config, None).await)
}

/// The changes, the same with a review or without: they are all config.toml's.
pub(super) fn writes<S: Scope>() -> Router<S> {
    Router::new()
        .route(
            "/language-servers/languages/{language}/server",
            put(choose::<S>),
        )
        .route(
            "/language-servers/servers/{id}",
            put(save::<S>).delete(remove::<S>),
        )
        .route(
            "/language-servers/languages/{language}/linters/{id}",
            put(lint::<S>),
        )
        .route(
            "/language-servers/languages/{language}/default",
            put(start_everywhere::<S>),
        )
}

/// `GET /api/language-servers`: every language nit has a server for, then each of yours that
/// serves a language nit has none for, and all of your servers.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct LanguageServers {
    languages: Vec<Language>,
    yours: Vec<YourServer>,
}

/// Where a language's server comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "LanguageKind"))]
pub(crate) enum Kind {
    /// nit knows servers for it (`servers`).
    Nit,
    /// Only a server of yours serves it: the language is its own, by your server's id.
    Yours,
    /// No server serves it: nit's own reading and its syntax diff are all there is.
    NoServer,
}

/// One language and the servers it has.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Language {
    /// nit's id for it (`typescript`), or your server's for a language only yours serve.
    id: String,
    name: String,
    kind: Kind,
    /// Its files' extensions, each with its LSP language id: what a server you add for it
    /// starts with.
    files: BTreeMap<String, String>,
    /// What nit reads of it without a server.
    reads: Reads,
    /// This repository has code in it, the review touches it, or its server is on.
    in_use: bool,
    /// Where its server starts.
    starts: Starts,
    /// What nit picks for it, in words; none for a language only yours serve.
    nits_choice: Option<String>,
    /// The server you chose: one of `servers`, or of yours. None is nit's choice.
    chosen: Option<String>,
    /// The servers nit knows for it.
    servers: Vec<KnownServer>,
    /// The server that answers, as it stands for this repository; none when the one you chose
    /// isn't there (`problem` says why).
    answering: Option<IntelProvider>,
    problem: Option<String>,
    /// Your servers that check its files beside the server.
    linters: Vec<Linter>,
}

/// What nit reads of a language on its own, without a server.
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Reads {
    /// Its outline, definitions and references.
    definitions: bool,
    /// A diff of its files by their syntax.
    syntax_diff: bool,
}

impl Reads {
    /// What nit reads of a language with these extensions: any of them is enough.
    fn of(extensions: &[String]) -> Self {
        let each = extensions.iter().map(|e| nit_core::reads(e));
        each.fold(Self::default(), |a, b| Self {
            definitions: a.definitions || b.definitions,
            syntax_diff: a.syntax_diff || b.syntax_diff,
        })
    }
}

/// Where a language's server starts: in every repository, and in this one over that.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Starts {
    /// In every repository that doesn't turn it off (`[languages.<id>] on`).
    everywhere: bool,
    /// This repository's choice, over every repository's: on, off, or none.
    here: Option<bool>,
    /// Why, on everywhere, it doesn't start in this repository on its own.
    held: Option<String>,
}

impl Starts {
    /// Where `server`, the one answering for a language, starts: `everywhere` as you chose.
    async fn of(config: &Config, review: Option<&Shared>, server: &str, everywhere: bool) -> Self {
        let here = review.and_then(|s| config.repo_server(&s.repo, server));
        let held = match review {
            Some(s) if everywhere && here.is_none() => s.held_back(server).await,
            _ => None,
        };
        Self {
            everywhere,
            here,
            held,
        }
    }
}

impl Language {
    /// A language with nothing but its files: no server, none chosen, nothing in use.
    fn bare(id: &str, name: &str, kind: Kind, files: BTreeMap<String, String>) -> Self {
        let extensions: Vec<String> = files.keys().cloned().collect();
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            kind,
            reads: Reads::of(&extensions),
            files,
            in_use: false,
            starts: Starts::default(),
            nits_choice: None,
            chosen: None,
            servers: Vec::new(),
            answering: None,
            problem: None,
            linters: Vec::new(),
        }
    }
}

/// A server nit knows for a language.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct KnownServer {
    id: String,
    name: String,
    /// It is on this machine for this checkout, past nit's guards.
    found: bool,
    /// How to get it, in words.
    install: String,
}

/// One of your servers as a linter of a language.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Linter {
    id: String,
    /// As it stands for this repository; none when it isn't there (`problem` says why).
    server: Option<IntelProvider>,
    problem: Option<String>,
}

/// A server of yours, as config.toml has it, for the form.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct YourServer {
    id: String,
    name: String,
    command: Vec<String>,
    extensions: BTreeMap<String, String>,
    /// As JSON text, or empty.
    initialization_options: String,
    /// Why nit can't run it as written.
    problem: Option<String>,
}

/// What nit says of a server you are adding or changing, before it is saved.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ServerCheck {
    problem: Option<String>,
}

/// A change to the language servers, saved in config.toml.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "LanguageServersSaved"))]
pub(crate) struct Saved {
    saved: bool,
}

/// Every language with a server, as `review`'s repository has them; with none, as you chose them.
pub(super) async fn listing(config: &Config, review: Option<&Shared>) -> LanguageServers {
    let (on, own, changed) = match review {
        Some(s) => (
            s.intel_on().await,
            own_extensions(s).await,
            s.changed_paths().await,
        ),
        None => (Vec::new(), Arc::default(), Vec::new()),
    };
    let problem = review.and_then(|s| packages::problem(&s.root, &changed));
    let servers = review.map_or_else(Vec::new, |s| s.intel.now());
    let lsp = |id: &str| servers.iter().find(|l| l.id() == id).cloned();
    let in_use = |files: &[String]| {
        files.iter().any(|ext| {
            own.contains(ext)
                || changed
                    .iter()
                    .any(|p| p.rsplit_once('.').is_some_and(|(_, e)| e == ext))
        })
    };
    // How a server stands, or why it isn't there. With no review none runs: only a broken one of
    // yours has something to say.
    let state = |id: String, files: &[String]| {
        let (server, on) = (lsp(&id), &on);
        let in_use = in_use(files);
        let problem = problem.as_ref();
        async move {
            match (review, server) {
                (Some(s), Some(server)) => {
                    (Some(describe(s, &server, on, in_use, problem).await), None)
                }
                (Some(_), None) => (None, Some(missing(config, &id))),
                (None, _) => (None, broken(config, &id)),
            }
        }
    };

    let mut out = Vec::new();
    for adapter in nit_lsp::adapters() {
        let files: BTreeMap<String, String> = adapter
            .languages
            .iter()
            .map(|(e, l)| ((*e).to_owned(), (*l).to_owned()))
            .collect();
        let extensions: Vec<String> = files.keys().cloned().collect();
        let chosen_here = config.languages.get(adapter.id);
        let chosen = chosen_here
            .map(|c| c.server.clone())
            .filter(|c| !c.is_empty());
        // One nit knows is nit's own server, pinned; one of yours is its own.
        let answers = match &chosen {
            Some(c) if !adapter.candidates.iter().any(|k| k.id == c) => c.clone(),
            _ => adapter.id.to_owned(),
        };
        let (answering, problem) = state(answers.clone(), &extensions).await;
        let mut linters = Vec::new();
        for id in chosen_here.map_or_else(Vec::new, |c| c.linters.clone()) {
            let (server, problem) = state(id.clone(), &extensions).await;
            linters.push(Linter {
                id,
                server,
                problem,
            });
        }
        // With no repository, what is on your PATH.
        let root = review.map_or_else(|| PathBuf::from("/"), |s| s.root.clone());
        let servers = known_servers(adapter.candidates, root).await;
        let everywhere = chosen_here.is_some_and(|c| c.on);
        out.push(Language {
            in_use: in_use(&extensions) || answering.as_ref().is_some_and(IntelProvider::is_on),
            starts: Starts::of(config, review, &answers, everywhere).await,
            nits_choice: Some(adapter.choice.to_owned()),
            chosen,
            servers,
            answering,
            problem,
            linters,
            ..Language::bare(adapter.id, adapter.name, Kind::Nit, files)
        });
    }
    for (id, server) in languages_of_their_own(config) {
        let extensions: Vec<String> = server.extensions.keys().cloned().collect();
        let (answering, problem) = state(id.clone(), &extensions).await;
        out.push(Language {
            in_use: in_use(&extensions) || answering.as_ref().is_some_and(IntelProvider::is_on),
            starts: Starts::of(config, review, &id, false).await,
            chosen: Some(id.clone()),
            answering,
            problem,
            ..Language::bare(
                &id,
                &named(&id, server),
                Kind::Yours,
                server.extensions.clone(),
            )
        });
    }
    let unserved = no_server(&out, &in_use);
    out.extend(unserved);
    LanguageServers {
        languages: out,
        yours: yours(config),
    }
}

/// Every language nit reads with no server, unless one `listed` serves its files.
fn no_server(listed: &[Language], in_use: &dyn Fn(&[String]) -> bool) -> Vec<Language> {
    let served: BTreeSet<&String> = listed.iter().flat_map(|l| l.files.keys()).collect();
    let is_served = |e: &str| served.iter().any(|s| s.as_str() == e);
    nit_core::UNSERVED
        .iter()
        .filter(|l| !l.extensions.iter().any(|(e, _)| is_served(e)))
        .map(|l| {
            let files = l.extensions.iter();
            let files = files.map(|(e, id)| ((*e).to_owned(), (*id).to_owned()));
            let language = Language::bare(l.id, l.name, Kind::NoServer, files.collect());
            let extensions: Vec<String> = language.files.keys().cloned().collect();
            Language {
                in_use: in_use(&extensions),
                ..language
            }
        })
        .collect()
}

/// The servers nit knows for a language, each found or not for the checkout at `root`.
async fn known_servers(
    candidates: &'static [nit_lsp::Candidate],
    root: PathBuf,
) -> Vec<KnownServer> {
    let found = tokio::task::spawn_blocking(move || {
        candidates
            .iter()
            .map(|c| (c.find)(&root).is_some())
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    candidates
        .iter()
        .zip(found.into_iter().chain(std::iter::repeat(false)))
        .map(|(c, found)| KnownServer {
            id: c.id.to_owned(),
            name: c.name.to_owned(),
            found,
            install: c.install.to_owned(),
        })
        .collect()
}

/// Yours that serve files of a language nit has no server for: a language of their own each,
/// unless they lint.
fn languages_of_their_own(config: &Config) -> Vec<(String, &LanguageServer)> {
    let lineup = super::servers::Lineup::of(config);
    config
        .declared_servers()
        .iter()
        .filter_map(|d| {
            let id = d.id();
            let server = config.language_servers.get(id)?;
            let alone = server
                .extensions
                .keys()
                .any(|e| lineup.language_of(&format!("x.{e}")).is_none());
            (alone && !lineup.is_linter(id)).then(|| (id.to_owned(), server))
        })
        .collect()
}

/// What a server of yours is called: its `name`, else its id.
fn named(id: &str, server: &LanguageServer) -> String {
    if server.name.is_empty() {
        id.to_owned()
    } else {
        server.name.clone()
    }
}

/// Why your server `id` can't run as config.toml has it; none for nit's own.
fn broken(config: &Config, id: &str) -> Option<String> {
    let known = nit_lsp::adapters().iter().any(|a| a.id == id);
    (!known
        && config
            .language_servers
            .get(id)
            .is_none_or(|s| s.declared(id).is_err()))
    .then(|| missing(config, id))
}

/// Why your server `id` isn't there to run.
fn missing(config: &Config, id: &str) -> String {
    match config.language_servers.get(id) {
        Some(server) => match server.declared(id) {
            Err(why) => {
                format!("Your server \"{id}\" {why}. Fix it in config.toml, or edit it here.")
            }
            Ok(_) => format!("Your server \"{id}\" isn't there."),
        },
        None => format!("There's no server \"{id}\" in config.toml any more."),
    }
}

fn yours(config: &Config) -> Vec<YourServer> {
    config
        .language_servers
        .iter()
        .map(|(id, s)| YourServer {
            id: id.clone(),
            name: named(id, s),
            command: s.command.clone(),
            extensions: s.extensions.clone(),
            initialization_options: if s.initialization_options.is_empty() {
                String::new()
            } else {
                serde_json::to_string_pretty(&s.initialization_options).unwrap_or_default()
            },
            problem: s.declared(id).err(),
        })
        .collect()
}

/// What `languageServer.check` takes: a server you are writing, and the id it had when it is one
/// of yours being changed.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Checked {
    #[cfg_attr(
        test,
        ts(
            type = "{ id: string; command: Array<string>; extensions: Record<string, string>; initializationOptions: string }"
        )
    )]
    entry: Entry,
    was: Option<String>,
}

/// `languageServer.check`: what nit would say of the server, nothing saved. The same with a
/// review or without: it reads config.toml only.
pub(crate) fn check(body: &Checked) -> ServerCheck {
    let config = &ConfigFile::shared().get().config;
    ServerCheck {
        problem: body.entry.check(config, body.was.as_deref()).err(),
    }
}

#[derive(Deserialize)]
struct Choice {
    /// None: nit's choice.
    server: Option<String>,
}

/// `PUT /language-servers/languages/{language}/server`: the server that answers for a language.
/// One of yours is chosen, not turned on: only you turn it on, from its switch.
async fn choose<S: Scope>(
    State(s): State<S>,
    Path(language): Path<String>,
    Json(body): Json<Choice>,
) -> ApiResult {
    let config = &ConfigFile::shared().get().config;
    if let Some(server) = &body.server {
        can_answer(config, &language, server).map_err(|e| fail(400, e))?;
    }
    write(&s, &languages::choose(&language, body.server.as_deref()))
}

/// Whether `server` can answer for `language`: one nit knows for it, or one of yours that runs
/// and serves its files.
fn can_answer(config: &Config, language: &str, server: &str) -> Result<(), String> {
    let adapter = nit_lsp::adapters()
        .into_iter()
        .find(|a| a.id == language)
        .ok_or_else(|| format!("nit has no language \"{language}\""))?;
    if adapter.candidates.iter().any(|c| c.id == server) {
        return Ok(());
    }
    serves(config, &adapter, server)
}

fn serves(config: &Config, adapter: &nit_lsp::Adapter, server: &str) -> Result<(), String> {
    let yours = config
        .language_servers
        .get(server)
        .ok_or_else(|| format!("There's no server \"{server}\""))?;
    yours
        .declared(server)
        .map_err(|why| format!("\"{server}\" {why}"))?;
    if adapter
        .languages
        .iter()
        .any(|(e, _)| yours.extensions.contains_key(*e))
    {
        Ok(())
    } else {
        Err(format!("\"{server}\" serves no {} files", adapter.name))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saving {
    entry: Entry,
    was: Option<String>,
    /// The language it is added for, and as what: its server, or a linter of it.
    language: Option<String>,
    role: Option<Role>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Role {
    Server,
    Linter,
}

/// `PUT /language-servers/servers/{id}`: your server written whole, and chosen for its language
/// or listed as a linter of it, in one change. `id` is the one it has after: `was` the one it
/// had, when it is renamed.
async fn save<S: Scope>(
    State(s): State<S>,
    Path(id): Path<String>,
    Json(body): Json<Saving>,
) -> ApiResult {
    if id.trim() != body.entry.id.trim() {
        return Err(fail(400, "the server's id is not the one in its address"));
    }
    let config = ConfigFile::shared().get().config.clone();
    let mut changes =
        languages::save(&config, &body.entry, body.was.as_deref()).map_err(|e| fail(400, e))?;
    let id = body.entry.id.trim();
    match (body.language.as_deref(), body.role) {
        (Some(language), Some(Role::Server)) => {
            changes.extend(languages::choose(language, Some(id)));
        }
        (Some(language), Some(Role::Linter)) => {
            changes.extend(languages::lint(&config, language, id, true));
        }
        _ => {}
    }
    write(&s, &changes)
}

/// `DELETE /language-servers/servers/{id}`: your server gone, and every place that named it.
/// Gone already is the same answer.
async fn remove<S: Scope>(State(s): State<S>, Path(id): Path<String>) -> ApiResult {
    let config = &ConfigFile::shared().get().config;
    if !config.language_servers.contains_key(&id) {
        return Err(fail(404, format!("There's no server \"{id}\"")));
    }
    write(&s, &languages::remove(config, &id))
}

#[derive(Deserialize)]
struct Everywhere {
    on: bool,
}

/// `PUT /language-servers/languages/{language}/default`: the server chosen for one of nit's
/// languages starts in every repository, or only where one turns it on. A repository that
/// turned it off keeps it off.
async fn start_everywhere<S: Scope>(
    State(s): State<S>,
    Path(language): Path<String>,
    Json(body): Json<Everywhere>,
) -> ApiResult {
    if !nit_lsp::adapters().iter().any(|a| a.id == language) {
        return Err(fail(400, format!("nit has no language \"{language}\"")));
    }
    write(&s, &languages::start_everywhere(&language, body.on))
}

#[derive(Deserialize)]
struct Linting {
    on: bool,
}

/// `PUT /language-servers/languages/{language}/linters/{id}`: one of yours checks a language's
/// files, or no longer does.
async fn lint<S: Scope>(
    State(s): State<S>,
    Path((language, id)): Path<(String, String)>,
    Json(body): Json<Linting>,
) -> ApiResult {
    let config = &ConfigFile::shared().get().config;
    if body.on {
        let adapter = nit_lsp::adapters()
            .into_iter()
            .find(|a| a.id == language)
            .ok_or_else(|| fail(400, format!("nit has no language \"{language}\"")))?;
        serves(config, &adapter, &id).map_err(|e| fail(400, e))?;
    }
    write(&s, &languages::lint(config, &language, &id, body.on))
}

fn write<S: Scope>(s: &S, changes: &Changes) -> ApiResult {
    let pairs: Vec<(&str, Value)> = changes
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    set_all(ConfigFile::shared(), s.store(), &pairs).map_err(internal)?;
    s.changed();
    ok(Saved { saved: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        nit_app::conf::file::read(text, &nit_app::conf::file::Loaded::default()).config
    }

    #[test]
    fn a_language_takes_its_own_servers_or_yours_that_serve_its_files() {
        let text = "[language-servers.tsgo]\ncommand = [\"tsgo\"]\nextensions = { ts = \"typescript\" }\n\n[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n\n[language-servers.half]\ncommand = [\"half\"]\n";
        let config = config(text);
        assert!(can_answer(&config, "typescript", "tsrs").is_ok());
        assert!(can_answer(&config, "typescript", "tsgo").is_ok());
        assert!(can_answer(&config, "typescript", "gopls").is_err());
        assert!(can_answer(&config, "typescript", "nix")
            .unwrap_err()
            .contains("serves no TypeScript files"));
        assert!(can_answer(&config, "typescript", "half")
            .unwrap_err()
            .contains("needs the extensions"));
        assert!(can_answer(&config, "cobol", "tsgo").is_err());
        assert!(missing(&config, "half").contains("Fix it in config.toml"));
        assert!(missing(&config, "gone").contains("no server \"gone\""));
    }

    #[tokio::test]
    async fn with_no_repository_each_language_lists_what_you_chose_and_who_could_answer() {
        let text = "[language-servers.tsgo]\ncommand = [\"tsgo\"]\nextensions = { ts = \"typescript\" }\n\n[language-servers.oxc]\ncommand = [\"oxc_language_server\"]\nextensions = { ts = \"typescript\", js = \"javascript\" }\n\n[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n\n[languages.typescript]\nserver = \"tsgo\"\nlinters = [\"oxc\"]\n";
        let listed = listing(&config(text), None).await;
        let ts = listed
            .languages
            .iter()
            .find(|l| l.id == "typescript")
            .unwrap();
        assert_eq!(ts.chosen.as_deref(), Some("tsgo"));
        assert!(ts.nits_choice.as_deref().unwrap().contains("tsc"));
        let known: Vec<_> = ts.servers.iter().map(|k| k.id.as_str()).collect();
        assert_eq!(known, ["tsc", "typescript-language-server", "tsrs"]);
        assert_eq!(
            ts.linters.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            ["oxc"]
        );
        assert!(
            ts.answering.is_none() && ts.problem.is_none(),
            "nothing runs, nothing is wrong"
        );
        // A language nit has no server for is one of its own; a linter isn't one.
        let ids: Vec<_> = listed.languages.iter().map(|l| l.id.as_str()).collect();
        assert!(ids.contains(&"nix") && !ids.contains(&"oxc") && !ids.contains(&"tsgo"));
        assert_eq!(listed.yours.len(), 3);
        // Your nixd serves Nix, so nit's Nix with no server isn't listed beside it.
        let nix: Vec<_> = listed
            .languages
            .iter()
            .filter(|l| l.files.contains_key("nix"))
            .collect();
        assert_eq!(nix.len(), 1);
        assert_eq!(nix[0].kind, Kind::Yours);
    }

    #[tokio::test]
    async fn every_language_nit_reads_is_listed_with_what_nit_does_for_it() {
        let listed = listing(&config("[languages.go]\non = true\n"), None).await;
        let by_id = |id: &str| listed.languages.iter().find(|l| l.id == id).unwrap();
        let sql = by_id("sql");
        assert_eq!(sql.kind, Kind::NoServer);
        assert!(sql.reads.definitions && sql.reads.syntax_diff && sql.answering.is_none());
        let yaml = by_id("yaml");
        assert!(!yaml.reads.definitions && yaml.reads.syntax_diff);
        assert!(by_id("go").starts.everywhere && !by_id("rust").starts.everywhere);
        assert!(
            by_id("rust").reads.definitions,
            "a language with a server is read without it too"
        );

        // Each grammar nit has reads some language listed: none is left out of the page.
        let exts: Vec<String> = listed
            .languages
            .iter()
            .flat_map(|l| l.files.keys().cloned())
            .collect();
        let at = |ext: &String| format!("x.{ext}");
        for lang in nit_core::Lang::ALL {
            assert!(
                exts.iter()
                    .any(|e| nit_core::Lang::from_path(&at(e)) == Some(lang)),
                "{lang:?}"
            );
        }
        for lang in nit_core::DiffLang::all_langs() {
            assert!(
                exts.iter()
                    .any(|e| nit_core::diff_language(&at(e)) == Some(*lang)),
                "{lang:?}"
            );
        }
    }
}
