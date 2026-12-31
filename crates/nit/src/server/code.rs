//! Questions about the code: symbols, definitions, references, hover and search. A language
//! server answers when one is on for the file; nit's own reading answers otherwise.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::api::{fail, internal, valid_name, ApiError};
use super::ops::{NoInput, PathInput, SidesInput};
use super::state::{AppState, Shared};
use nit_ai::tools::Question;
use nit_app::sync::lock;
use nit_app::term;
use nit_app::types::Side;
use nit_code::navigate::{Location, SearchOptions, Uses};
use nit_repo::git;
use nit_repo::packages::Problem;

/// A question's answer, as an agent's tool reads it.
type Answered = Result<Value, ApiError>;

/// A question's typed answer.
type Answer<T> = Result<T, ApiError>;

/// A typed answer as an agent's tool reads it.
fn as_json<T: serde::Serialize>(answer: Answer<T>) -> Answered {
    answer.map(|a| json!(a))
}

/// A line of one side of a file of the review: where a code question is asked.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LineInput {
    pub path: String,
    pub side: Side,
    /// 1-based.
    pub line: u32,
}

impl LineInput {
    /// The place, when the path is a file inside the checkout and the line is one.
    fn valid(&self, s: &AppState) -> Option<(String, Side, u32)> {
        (self.line >= 1 && s.valid_path(&self.path))
            .then(|| (self.path.clone(), self.side, self.line))
    }

    /// The same.
    ///
    /// # Errors
    /// 400 when it isn't one.
    fn at(&self, s: &AppState) -> Answer<(String, Side, u32)> {
        self.valid(s).ok_or_else(|| fail(400, "invalid position"))
    }
}

/// The identifier at a column of a line.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ColumnInput {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    pub at: LineInput,
    pub col: u32,
}

/// `code.definition`: a name on a line, or a column to read the identifier from (⌘-click on a
/// token).
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DefinitionInput {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    pub at: LineInput,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub col: Option<u32>,
}

/// `code.references`: a name, and where it was asked about, which a file only a language server
/// reads needs.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ReferencesInput {
    pub name: String,
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    pub at: LineInput,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub col: Option<u32>,
}

/// `file.symbols`: a file's declarations on both sides; `old: false` leaves out the base's.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SymbolsInput {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    pub sides: SidesInput,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub old: Option<bool>,
}

/// `files.find`: files by a fuzzy name.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FindInput {
    pub q: String,
}

/// A commit by its sha.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ShaInput {
    pub sha: String,
}

impl ShaInput {
    /// The sha, when it is 7 to 64 hex digits.
    ///
    /// # Errors
    /// 400 when it isn't.
    fn sha(&self) -> Answer<&str> {
        let sha = self.sha.as_str();
        if (7..=64).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(sha)
        } else {
            Err(fail(400, "invalid commit"))
        }
    }
}

/// `code.outside`: an outside place by the id its definition answer gave.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct OutsideInput {
    pub id: u64,
}

/// `package.info`: a package by its ecosystem and name, and the version the code asks for.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PackageInput {
    pub eco: String,
    pub name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub spec: Option<String>,
}

/// `search.text`: text or an expression in the folder; `after` is the cursor of the page before.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SearchInput {
    pub q: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub regex: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub case: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub after: Option<String>,
}

/// `file.symbols`.
pub(super) async fn symbols(s: Shared, input: SymbolsInput) -> Answer<Value> {
    let (path, prev) = input.sides.sides(&s)?;
    Ok(s.nav
        .symbols(path, Some(prev), input.old.unwrap_or(true))
        .await)
}

/// `files.find`: none for an empty query or one over 200 bytes.
pub(super) async fn files(s: Shared, input: FindInput) -> Answer<Vec<String>> {
    let query = input.q.as_str();
    if query.trim().is_empty() || query.len() > 200 {
        return Ok(Vec::new());
    }
    serde_json::from_value(s.nav.files(query).await).map_err(internal)
}

/// `files.all`: every file git tracks, for the file list's "All files".
pub(super) async fn all_files(s: Shared, _: NoInput) -> Answer<Vec<String>> {
    Ok(git::ls_files(&s.root).await)
}

/// The commits the page lists, and whether they are the review's own.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Commits {
    /// False when the review has none and these are the branch's latest.
    own: bool,
    commits: Vec<git::Commit>,
}

/// `commits.list`: the commits this review is made of; with nothing changed, the branch's latest
/// ones.
pub(super) async fn commits(s: Shared, _: NoInput) -> Answer<Commits> {
    let (own, commits) = listed(&s).await;
    Ok(Commits { own, commits })
}

/// The commits the page lists, and whether they are this review's own.
async fn listed(s: &AppState) -> (bool, Vec<git::Commit>) {
    let own = git::commits(&s.root, &format!("{}..HEAD", s.base), 200).await;
    if own.is_empty() {
        return (false, git::commits(&s.root, "HEAD", 50).await);
    }
    (true, own)
}

/// `commits.sizes`: what each of those commits changed, by its id. A commit never changes: one
/// read before isn't read again.
pub(super) async fn commit_sizes(
    s: Shared,
    _: NoInput,
) -> Answer<HashMap<String, git::CommitSize>> {
    let (_, commits) = listed(&s).await;
    let mut kept = s.commit_sizes.lock().await;
    let new: Vec<String> = commits
        .iter()
        .map(|c| c.sha.clone())
        .filter(|sha| !kept.contains_key(sha))
        .collect();
    if !new.is_empty() {
        let read = git::commit_sizes(&s.root, &new).await;
        // The ones listed before and gone since (a rebase) go.
        kept.retain(|sha, _| commits.iter().any(|c| c.sha == *sha));
        kept.extend(read);
    }
    Ok(kept.clone())
}

/// `commit.patch`: what one commit changed, as a patch.
pub(super) async fn commit_patch(s: Shared, input: ShaInput) -> Answer<String> {
    Ok(git::commit_patch(&s.root, input.sha()?).await)
}

/// One commit, its message and what it changed.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct CommitInfo {
    commit: git::Commit,
    size: git::CommitSize,
}

/// `commit.get`: one commit by its sha.
pub(super) async fn commit(s: Shared, input: ShaInput) -> Answer<CommitInfo> {
    let sha = input.sha()?;
    let Some((commit, size)) = git::commit_info(&s.root, sha).await else {
        return Err(fail(404, format!("There's no commit {sha} here")));
    };
    Ok(CommitInfo { commit, size })
}

/// `file.blame`: the commit that last changed each line of a file.
pub(super) async fn blame(s: Shared, input: PathInput) -> Answer<git::Blame> {
    Ok(git::blame(&s.root, input.path(&s)?).await)
}

/// `file.tokenDiff`: a changed file's diff by syntax.
pub(super) async fn token_diff(s: Shared, input: PathInput) -> Answer<Value> {
    let path = input.path(&s)?;
    let text = s.patch(false).await;
    Ok(s.nav.token_diff(path, &text).await)
}

/// The SQL functions and views a file restates, against their earlier definitions
/// (`nit-code`, `navigate/restated.rs`).
async fn restated_answer(s: &Shared, input: PathInput) -> Answered {
    let path = input.path(s)?;
    let text = s.patch(false).await;
    Ok(s.nav.restated(path, &text).await)
}

/// What the change can break: the declarations it changes or removes that lines it doesn't
/// touch still use (`nit-code`, `navigate/impact.rs`).
/// With a language server on for the repository, its references are the uses of each
/// declaration it can be asked about, once it has read the project: before that it answers
/// with the part it has read, which is no count of uses.
async fn impact_answer(s: &Shared) -> Answered {
    use nit_lsp::code_intel::Answer;
    use nit_lsp::Phase;
    let text = s.patch(false).await;
    let on = s.intel_live().await;
    if on.is_empty() {
        return Ok(s.nav.impact(&text).await);
    }
    let mut phases = HashMap::new();
    let servers = s.intel.now();
    for server in servers.iter().filter(|l| on.iter().any(|id| id == l.id())) {
        phases.insert(server.id().to_owned(), server.status().await.phase);
    }
    // One question starts a server nobody has asked yet.
    let started = Mutex::new(HashSet::new());
    let (phases, started) = (&phases, &started);
    let ask = |path: String, line: u32, col: u32| {
        let s = Arc::clone(s);
        async move {
            let Some(server) = s.server_for(&path).await else {
                return Answer::Unavailable(String::new());
            };
            let references = || server.references(&path, line, col);
            match phases.get(server.id()) {
                Some(Phase::Ready) => references().await,
                // Started in the background: asking it now would wait for it to load the
                // project (18s for TypeScript on a large one).
                Some(Phase::Idle) => {
                    if lock(started).insert(server.id().to_owned()) {
                        let _ = server.start(std::time::Duration::ZERO).await;
                    }
                    Answer::NotReady
                }
                Some(Phase::Starting | Phase::Loading | Phase::Restarting) => Answer::NotReady,
                _ => Answer::Unavailable(String::new()),
            }
        }
    };
    Ok(s.nav.impact_exact(&text, ask).await)
}

/// `change.impact`.
pub(super) async fn impact(s: Shared, _: NoInput) -> Answer<Value> {
    impact_answer(&s).await
}

/// `change.merge`: how the review's base stands against it: the files a merge would conflict in
/// (`nit-repo`, `merge.rs`), and what it would break without a conflict (`nit-code`, `navigate/impact.rs`).
/// Read from commits: changes not committed yet are not part of the merge.
pub(super) async fn merge(s: Shared, _: NoInput) -> Answer<MergeCheck> {
    let check = nit_repo::merge::check(&s.root, &s.base, &s.merge_base()).await;
    let breaks = if check.theirs.is_empty() {
        None
    } else {
        let patch = s.patch(false).await;
        Some(s.nav.merge_breaks(&patch, &check.theirs, &check.tip).await)
    };
    Ok(MergeCheck {
        base: s.base.clone(),
        behind: check.behind,
        conflicts: check.conflicts.clone(),
        breaks,
    })
}

/// How the review's base stands against it (`change.merge`).
#[derive(serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct MergeCheck {
    base: String,
    /// Commits the base has that the branch doesn't.
    behind: usize,
    /// The files a merge would conflict in; null when git can't say.
    conflicts: Option<Vec<nit_repo::merge::Conflict>>,
    /// New lines that name what the base removed or changed; null when the base hasn't moved.
    breaks: Option<nit_code::navigate::Answered>,
}

/// Whether only a language server reads `path`: nit has no grammar for it, and a server that
/// serves it is on. Names are then the line's words, and there is no reading of nit's own to
/// fall back to.
async fn only_server_reads(s: &AppState, path: &str) -> bool {
    nit_core::Lang::from_path(path).is_none() && s.server_for(path).await.is_some()
}

/// The words of a line only a language server reads, with their columns; `None` where nit finds
/// the names itself.
async fn words(s: &AppState, path: &str, side: Side, line: u32) -> Option<Vec<(String, u32)>> {
    if !only_server_reads(s, path).await {
        return None;
    }
    Some(s.nav.words(path, side, line).await)
}

/// An answer with no places, where no one read the file: its server is off, loading, or finds
/// none, and a name another language happens to declare is no answer for it.
fn unread(name: &str) -> Definitions {
    Definitions {
        name: Some(name.to_owned()),
        results: Vec::new(),
        source: None,
        note: None,
    }
}

async fn identifier_at(
    s: &AppState,
    path: &str,
    side: Side,
    line: u32,
    col: u32,
) -> Option<String> {
    let Some(words) = words(s, path, side, line).await else {
        return s.nav.identifier_at(path, side, line, col).await;
    };
    let on = |(name, at): &(String, u32)| {
        let len = u32::try_from(name.encode_utf16().count()).unwrap_or(0);
        (*at..at + len).contains(&col)
    };
    words.into_iter().find(on).map(|(name, _)| name)
}

async fn column_of(s: &AppState, path: &str, side: Side, line: u32, name: &str) -> Option<u32> {
    let Some(words) = words(s, path, side, line).await else {
        return s.nav.column_of(path, side, line, name).await;
    };
    words.into_iter().find(|(n, _)| n == name).map(|(_, at)| at)
}

/// A name on a line, and the column it starts at.
#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "LineIdentifier"))]
pub(super) struct Identifier {
    name: String,
    col: u32,
}

/// `code.identifiers`: the names on a line.
pub(super) async fn identifiers(s: Shared, input: LineInput) -> Answer<Vec<Identifier>> {
    let (path, side, line) = input.at(&s)?;
    let Some(words) = words(&s, &path, side, line).await else {
        let found = s.nav.identifiers(&path, side, line).await;
        return serde_json::from_value(found).map_err(internal);
    };
    let words = words
        .into_iter()
        .map(|(name, col)| Identifier { name, col });
    Ok(words.collect())
}

async fn definition_answer(s: &Shared, input: &DefinitionInput) -> Answer<Definitions> {
    let (path, side, line) = input.at.at(s)?;
    // A name, or a column to read the identifier from (⌘-click on a token).
    let col = input.col;
    let name = match &input.name {
        Some(name) => Some(name.clone()),
        None => match col {
            Some(col) => identifier_at(s, &path, side, line, col).await,
            None => None,
        },
    };
    let Some(name) = name.filter(|n| valid_name(n)) else {
        return Ok(Definitions {
            name: None,
            results: Vec::new(),
            source: None,
            note: None,
        });
    };
    let text = s.patch(false).await;
    // A removed line is only in the base, which no language server reads: a name the change kept
    // is asked about where it is now, and one it took away is read in the base.
    let (path, side, line, col) = if side == Side::Additions {
        (path, side, line, col)
    } else if let Some((now, now_line, now_col)) =
        s.nav.new_side_of(&name, &path, line, &text).await
    {
        (now, Side::Additions, now_line, Some(now_col))
    } else if only_server_reads(s, &path).await {
        return Ok(unread(&name));
    } else {
        let found = s.nav.base_definition(&name, &path, line, &text).await;
        return Ok(Definitions::read(name, found));
    };
    // A language server knows the working tree, not the base: only the new side goes to it.
    let server = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions);
    // The server answered, and found none: not one still loading or unavailable.
    let mut found_none = false;
    if let Some(server) = &server {
        let col = match col {
            Some(col) => Some(col),
            None => column_of(s, &path, side, line, &name).await,
        };
        if let Some(col) = col {
            let answer = server.definition(&path, line, col).await;
            found_none = matches!(&answer, nit_lsp::code_intel::Answer::Found(p) if p.is_empty());
            if let Some(places) = exact(answer, "Definitions") {
                let results = placed(s, server, places, &text, true).await;
                return Ok(Definitions {
                    name: Some(name),
                    results,
                    source: Some(FoundBy::Lsp),
                    note: None,
                });
            }
        }
    }
    if only_server_reads(s, &path).await {
        return Ok(unread(&name));
    }
    let found = s.nav.definition(&name, &path, side, line, &text).await;
    // Neither found it: why, when it is a package's name the server can't see.
    let unseen = match &server {
        Some(server) if found_none && found.is_empty() => {
            unseen(s, server, &path, line, &name).await
        }
        _ => None,
    };
    Ok(Definitions {
        note: unseen.map(|u| match u.packages {
            Some(problem) => format!("{} {}", u.why, problem.warning),
            None => u.why,
        }),
        ..Definitions::read(name, found)
    })
}

/// `code.definition`.
pub(super) async fn definition(s: Shared, input: DefinitionInput) -> Answer<Definitions> {
    definition_answer(&s, &input).await
}

/// Who found a place: a language server, or nit's own reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub(super) enum FoundBy {
    Lsp,
    TreeSitter,
}

/// A place in a definition, places or references answer, and who found it, so the page never
/// shows one list from two. One outside the review (a dependency, the standard library) has
/// `outside`.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Place {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    at: Location,
    /// Unsaid on the places of nit's own references.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    source: Option<FoundBy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    outside: Option<Outside>,
}

impl Place {
    fn found_by(source: FoundBy) -> impl Fn(Location) -> Self {
        move |at| Self {
            at,
            source: Some(source),
            outside: None,
        }
    }

    fn unsaid(at: Location) -> Self {
        Self {
            at,
            source: None,
            outside: None,
        }
    }
}

/// Where a name is declared (`code.definition`). `name` is null when there was none to ask
/// about; `source` is null when nobody could read the file.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Definitions {
    name: Option<String>,
    results: Vec<Place>,
    source: Option<FoundBy>,
    /// Why there are none, when nit can tell: the name comes from a package the language
    /// server can't see from this file.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    note: Option<String>,
}

impl Definitions {
    /// nit's own reading's answer.
    fn read(name: String, found: Vec<Location>) -> Self {
        Self {
            name: Some(name),
            results: labelled(found, FoundBy::TreeSitter),
            source: Some(FoundBy::TreeSitter),
            note: None,
        }
    }
}

/// A language server's places as the page's locations: those in the checkout read as nit reads
/// them (as `definitions`, with their kind and snippet), then those outside it.
async fn placed(
    s: &AppState,
    server: &Arc<nit_lsp::Lsp>,
    places: Vec<nit_lsp::code_intel::Place>,
    text: &str,
    definitions: bool,
) -> Vec<Place> {
    let (inside, outside): (Vec<_>, Vec<_>) = places.into_iter().partition(|p| p.outside.is_none());
    let found = s.nav.locations(&inside, text, definitions).await;
    let mut results = labelled(found, FoundBy::Lsp);
    for place in outside {
        results.push(outside_result(s, server, place).await);
    }
    results
}

/// The most outside places a review remembers; the oldest goes first.
const OUTSIDE_KEPT: usize = 32;
/// The largest outside file nit reads, and the lines it gives around the definition.
const OUTSIDE_BYTES: u64 = 1_000_000;
const OUTSIDE_AROUND: usize = 100;

/// An outside place's file, if it is small enough and UTF-8.
fn outside_text(path: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    (meta.is_file() && meta.len() <= OUTSIDE_BYTES)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
}

/// `line`'s neighbourhood in `text`: the first line's number and the lines.
fn around(text: &str, line: u32, before: usize, after: usize) -> (u32, String) {
    let lines: Vec<&str> = text.split('\n').collect();
    let at = (line.saturating_sub(1) as usize).min(lines.len());
    let start = at.saturating_sub(before);
    let end = (at + after + 1).min(lines.len());
    (
        u32::try_from(start + 1).unwrap_or(1),
        lines[start..end].join("\n"),
    )
}

/// A definition outside the checkout, as the peek shows it: read-only, with its package and
/// version, the server's hover at it, and the lines from the definition on. It is remembered by
/// id, so the page can ask for more of the file without ever naming a path.
async fn outside_result(
    s: &AppState,
    server: &Arc<nit_lsp::Lsp>,
    place: nit_lsp::code_intel::Place,
) -> Place {
    use nit_lsp::code_intel::Answer;
    let id = {
        let mut kept = lock(&s.outside);
        if let Some((id, _)) = kept.iter().find(|(_, p)| *p == place) {
            *id
        } else {
            let id = kept.last().map_or(1, |(id, _)| id + 1);
            kept.push((id, place.clone()));
            let over = kept.len().saturating_sub(OUTSIDE_KEPT);
            kept.drain(..over);
            id
        }
    };
    let hover = match server.hover(&place.path, place.line, place.col).await {
        Answer::Found(markdown) => markdown,
        _ => None,
    };
    let text = outside_text(&place.path);
    let line_text = text
        .as_deref()
        .map_or_default(|t| nit_code::navigate::line_of(t, place.line))
        .trim()
        .to_owned();
    let snippet = text.as_deref().map(|t| around(t, place.line, 0, 14));
    let there = place.outside.unwrap_or_default();
    let (snippet_start, snippet) = snippet.unzip();
    Place {
        at: Location {
            path: term::tilde(Path::new(&place.path)),
            line: place.line,
            col: place.col,
            text: line_text,
            in_diff: false,
            changed: false,
            kind: None,
            snippet,
            snippet_start,
            side: None,
            removed: false,
        },
        source: Some(FoundBy::Lsp),
        outside: Some(Outside {
            id,
            package: there.package,
            version: there.version,
            hover,
        }),
    }
}

/// A place outside the review (a dependency, the standard library): read-only, known to the
/// server by `id` (`code.outside`), with its package and the server's hover at it.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Outside {
    id: u64,
    package: Option<String>,
    version: Option<String>,
    hover: Option<String>,
}

/// `code.outside`: more of an outside definition's file, by the id its definition answer gave: up
/// to `OUTSIDE_AROUND` lines either side. Read-only; a file over 1 MB or not UTF-8 has no source.
pub(super) async fn outside(s: Shared, input: OutsideInput) -> Answer<OutsideSource> {
    let id = input.id;
    let place = lock(&s.outside)
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, p)| p.clone())
        .ok_or_else(|| fail(404, "no such place; ask for the definition again"))?;
    let text = outside_text(&place.path);
    let (start, lines) = text.as_deref().map_or((place.line, String::new()), |t| {
        around(t, place.line, OUTSIDE_AROUND, OUTSIDE_AROUND)
    });
    let there = place.outside.unwrap_or_default();
    Ok(OutsideSource {
        path: term::tilde(Path::new(&place.path)),
        line: place.line,
        col: place.col,
        package: there.package,
        version: there.version,
        start,
        source: text.is_some().then_some(lines),
    })
}

/// More of an outside place's file (`code.outside`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct OutsideSource {
    path: String,
    line: u32,
    col: u32,
    package: Option<String>,
    version: Option<String>,
    /// The line `source` starts at.
    start: u32,
    /// Null for a big or binary file.
    source: Option<String>,
}

/// `package.info`: a package's card, from its registry. Only the page's ⌘-click asks; the
/// registry is sent the package's name and nothing else.
pub(super) async fn package(_s: Shared, input: PackageInput) -> Answer<Value> {
    use nit_code::packages;
    let (eco, name) = (input.eco.parse(), input.name.as_str());
    let Ok(eco) = eco else {
        return Err(fail(400, "That isn't a package name."));
    };
    if !packages::valid(eco, name) {
        return Err(fail(400, "That isn't a package name."));
    }
    packages::lookup(eco, name, input.spec.as_deref().unwrap_or_default())
        .await
        .map_err(|e| fail(502, e))
}

/// What the language server knows about the identifier at a column (its type, its docs) as
/// Markdown. A language server reads the working tree, not the base: on a removed line the name is
/// asked about where the change kept it, or, when the change took it away, its declaration in the
/// base is shown and says so. `null` when there is nothing to say, or nobody who could say it yet
/// (`loading`).
async fn hover_answer(s: &Shared, input: &ColumnInput) -> Answer<Hover> {
    use nit_lsp::code_intel::Answer;
    let (path, side, line) = input.at.at(s)?;
    let col = input.col;
    let (path, side, line, col) = match on_new_side(s, &path, side, line, col).await {
        Moved::Here => (path, side, line, col),
        Moved::To(now, now_line, now_col) => (now, Side::Additions, now_line, now_col),
        Moved::Gone(name) => {
            let markdown = removed_hover(s, &name, &path, line).await;
            return Ok(Hover::read(markdown, None));
        }
    };
    let mut loading = false;
    if let Some(server) = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions)
    {
        let by_server = |markdown, packages| Hover {
            markdown,
            source: Some(FoundBy::Lsp),
            loading: None,
            packages,
            why: None,
        };
        match server.hover(&path, line, col).await {
            Answer::Found(Some(markdown)) => {
                let packages = super::intel::packages_for(s, &path).await;
                return Ok(by_server(Some(markdown), Some(packages)));
            }
            Answer::Found(None) => {
                let name = identifier_at(s, &path, side, line, col).await;
                let unseen = match name.filter(|n| valid_name(n)) {
                    Some(name) => unseen(s, &server, &path, line, &name).await,
                    None => None,
                };
                let Some(Unseen { why, packages }) = unseen else {
                    return Ok(by_server(None, None));
                };
                return Ok(Hover {
                    why: Some(why),
                    ..by_server(None, Some(packages))
                });
            }
            Answer::NotReady => loading = true,
            Answer::Unavailable(_) => {}
        }
    }
    // nit's own reading: the declaration's first line, when exactly one is found.
    let markdown = hover_from_syntax(s, &path, side, line, col).await;
    Ok(Hover::read(markdown, Some(loading)))
}

/// Why a language server said nothing about a name, when nit can tell, and the checkout's
/// packages as the server reads them (none wrong, or what to install).
struct Unseen {
    why: String,
    packages: Option<Problem>,
}

/// Why the language server said nothing about `name` on `line` of `path`, when it comes from a
/// package: the server can't see that package from the file. With the checkout's packages not
/// installed, that is why, and the card offers to install them; else, for the TypeScript server,
/// a file outside every tsconfig gets no package types. None for a name declared
/// here or brought in from the project's own files: saying nothing is then the answer, as it is
/// for a word that isn't a name.
async fn unseen(
    s: &AppState,
    server: &nit_lsp::Lsp,
    path: &str,
    line: u32,
    name: &str,
) -> Option<Unseen> {
    let spec = s.nav.package_of(name, path, line).await?;
    let packages = super::intel::packages_for(s, path).await;
    let program = server.running().await;
    let tsconfig = server.id() == super::intel::TYPESCRIPT && packages.is_none();
    let why = why_unseen(program.as_deref(), server.id(), name, &spec, tsconfig);
    Some(Unseen { why, packages })
}

/// The server that can't see `spec`'s `name`, in words. With `tsconfig`, the TypeScript server
/// with the checkout's packages installed: then the file is likely outside every tsconfig, and
/// typescript-language-server, which gives such a file the project's package types, may see it.
fn why_unseen(program: Option<&str>, id: &str, name: &str, spec: &str, tsconfig: bool) -> String {
    let who = program.map_or_else(|| format!("The {id} language server"), str::to_owned);
    let mut why = format!(
        "{who} has nothing on `{name}` (from `{spec}`): it can't see that package from this file."
    );
    if tsconfig {
        why.push_str(" A file outside every tsconfig gets no package types: add it to one");
        if program != Some("typescript-language-server") {
            why.push_str(", or try typescript-language-server for this repo");
        }
        why.push('.');
    }
    why
}

/// What is known of the identifier at a column (`code.hover`), as Markdown; null when there is
/// nothing to say.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Hover {
    markdown: Option<String>,
    source: Option<FoundBy>,
    /// Whether a language server that could say is still reading the project; said when nit's
    /// own reading answered after one was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    loading: Option<bool>,
    /// What is wrong with the checkout's packages, said when a language server found something:
    /// null when nothing is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    #[allow(
        clippy::option_option,
        reason = "unsaid where no server answered; null where its packages are fine"
    )]
    packages: Option<Option<Problem>>,
    /// Why the language server said nothing, when nit can tell (the name comes from a package
    /// it can't see from this file): the card says it in place of the docs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    why: Option<String>,
}

impl Hover {
    /// nit's own reading's answer: its source only when it found something.
    fn read(markdown: Option<String>, loading: Option<bool>) -> Self {
        Self {
            source: markdown.as_ref().map(|_| FoundBy::TreeSitter),
            markdown,
            loading,
            packages: None,
            why: None,
        }
    }
}

/// `code.hover`.
pub(super) async fn hover(s: Shared, input: ColumnInput) -> Answer<Hover> {
    hover_answer(&s, &input).await
}

/// Where a question at a column stands once a removed line is taken into account.
enum Moved {
    /// Asked on the new side, or on an old line with no name under the column: as it is.
    Here,
    /// A name the change kept: asked where it is now.
    To(String, u32, u32),
    /// A name the change took away.
    Gone(String),
}

/// For a column of a removed line: the same name in the working tree, when the change kept it.
async fn on_new_side(s: &AppState, path: &str, side: Side, line: u32, col: u32) -> Moved {
    if side == Side::Additions {
        return Moved::Here;
    }
    let Some(name) = identifier_at(s, path, side, line, col)
        .await
        .filter(|n| valid_name(n))
    else {
        return Moved::Here;
    };
    let text = s.patch(false).await;
    match s.nav.new_side_of(&name, path, line, &text).await {
        Some((now, now_line, now_col)) => Moved::To(now, now_line, now_col),
        None => Moved::Gone(name),
    }
}

/// A hover on a name a change took away: its declaration as the base had it, read by nit, and a
/// line saying the branch no longer has it (or, for a declaration still there, where it is).
async fn removed_hover(s: &AppState, name: &str, path: &str, line: u32) -> Option<String> {
    if only_server_reads(s, path).await {
        return None;
    }
    let text = s.patch(false).await;
    let found = s.nav.base_definition(name, path, line, &text).await;
    let [only] = found.as_slice() else {
        return None;
    };
    let at = only.path.as_str();
    let source = if only.removed {
        git::read_at_ref(&s.root, &s.merge_base(), at)
            .await
            .ok()
            .flatten()
    } else {
        git::read_working(&s.root, at).await
    };
    let card = signature_card(only, source.as_deref())?;
    let note = if only.removed {
        "*Removed in this change: this is the base's declaration.*"
    } else {
        "*Gone from this line; still declared in the branch.*"
    };
    Some(format!(
        "{card}

{note}"
    ))
}

/// A declaration's first line as a code block, with the comment above it in `source`.
fn signature_card(found: &Location, source: Option<&str>) -> Option<String> {
    let first = found.snippet.as_deref()?.lines().next()?.trim_end();
    let signature = first.strip_suffix('{').unwrap_or(first).trim_end();
    let lang = nit_core::Lang::from_path(&found.path).map_or("", |l| l.name());
    let start = found.snippet_start.unwrap_or(0);
    let docs = source
        .map(|text| doc_above(text, start.into()))
        .filter(|d| !d.is_empty())
        .map_or_else(String::new, |d| format!("\n\n{d}"));
    Some(format!(
        "```{}\n{signature}\n```{docs}",
        lang.to_lowercase()
    ))
}

/// The signature line of the one declaration nit's own reading finds for the identifier at a
/// column, as a code block; `None` when there isn't exactly one.
async fn hover_from_syntax(
    s: &AppState,
    path: &str,
    side: Side,
    line: u32,
    col: u32,
) -> Option<String> {
    let name = s.nav.identifier_at(path, side, line, col).await?;
    if !valid_name(&name) {
        return None;
    }
    let text = s.patch(false).await;
    let found = s.nav.definition(&name, path, side, line, &text).await;
    let [only] = found.as_slice() else {
        return None;
    };
    let at = only.path.as_str();
    // A guess by name alone: another language's declaration of it is most likely something else.
    let lang = nit_core::Lang::from_path;
    if let (Some(here), Some(there)) = (lang(path), lang(at)) {
        if !here.shares_names_with(there) {
            return None;
        }
    }
    let source = git::read_working(&s.root, at).await;
    signature_card(only, source.as_deref())
}

/// The comment just above line `start` (1-based) of `text`, without its markers: a declaration's
/// docs (`///`, `/** */`, `#`, `--`), past any attributes or decorators between.
fn doc_above(text: &str, start: u64) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let first = usize::try_from(start.saturating_sub(1))
        .unwrap_or(0)
        .min(lines.len());
    let mut doc: Vec<String> = Vec::new();
    for line in lines[..first].iter().rev().map(|l| l.trim()) {
        let attribute = line.starts_with("#[") || line.starts_with('@');
        if attribute && doc.is_empty() {
            continue;
        }
        let comment = ["///", "//!", "//", "/**", "/*", "*/", "*", "#", "--"]
            .iter()
            .find_map(|m| line.strip_prefix(m));
        match comment {
            Some(rest) => doc.push(rest.trim_end_matches("*/").trim().to_owned()),
            None => break,
        }
    }
    doc.reverse();
    let doc = doc.join("\n");
    doc.trim().to_owned()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    TypeDefinition,
    Implementations,
    Callers,
}

/// A question only a language server answers (the type's definition, implementations, callers),
/// at a column of the new side. Without a server, or while it loads, the answer is empty and
/// says why.
async fn ask_server(s: &AppState, input: &ColumnInput, ask: Ask) -> Answer<ServerPlaces> {
    use nit_lsp::code_intel::Answer;
    let (path, side, line) = input.at.at(s)?;
    let col = input.col;
    let (path, side, line, col) = match on_new_side(s, &path, side, line, col).await {
        Moved::Here => (path, side, line, col),
        Moved::To(now, now_line, now_col) => (now, Side::Additions, now_line, now_col),
        Moved::Gone(_) => {
            let note = "removed in this change: the branch has nothing to ask about";
            return Ok(ServerPlaces::none(Some(note.to_owned()), false));
        }
    };
    let Some(server) = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions)
    else {
        let note = "needs a language server".to_owned();
        return Ok(ServerPlaces::none(Some(note), false));
    };
    let answer = match ask {
        Ask::TypeDefinition => server.type_definition(&path, line, col).await,
        Ask::Implementations => server.implementations(&path, line, col).await,
        Ask::Callers => server.incoming_calls(&path, line, col).await,
    };
    let places = match answer {
        Answer::Found(places) => places,
        Answer::NotReady => return Ok(ServerPlaces::none(None, true)),
        Answer::Unavailable(why) => return Ok(ServerPlaces::none(Some(why), false)),
    };
    let text = s.patch(false).await;
    let results = placed(s, &server, places, &text, ask != Ask::Callers).await;
    Ok(ServerPlaces {
        results,
        source: Some(FoundBy::Lsp),
        note: None,
        loading: false,
    })
}

/// What only a language server answers (`code.typeDefinition`, `code.implementations`,
/// `code.callers`): its places, or why there are none.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct ServerPlaces {
    results: Vec<Place>,
    source: Option<FoundBy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    note: Option<String>,
    /// The server is still reading the project.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional = nullable))]
    loading: bool,
}

impl ServerPlaces {
    fn none(note: Option<String>, loading: bool) -> Self {
        Self {
            results: Vec::new(),
            source: None,
            note,
            loading,
        }
    }
}

/// `code.typeDefinition`.
pub(super) async fn type_definition(s: Shared, input: ColumnInput) -> Answer<ServerPlaces> {
    ask_server(&s, &input, Ask::TypeDefinition).await
}

/// `code.implementations`.
pub(super) async fn implementations(s: Shared, input: ColumnInput) -> Answer<ServerPlaces> {
    ask_server(&s, &input, Ask::Implementations).await
}

/// `code.callers`.
pub(super) async fn callers(s: Shared, input: ColumnInput) -> Answer<ServerPlaces> {
    ask_server(&s, &input, Ask::Callers).await
}

/// The place an agent's question names, with the column of its name there: the page asks at a
/// column, an agent names the identifier.
async fn column_for(s: &AppState, at: &nit_ai::tools::At) -> Result<ColumnInput, String> {
    let side = if at.old {
        Side::Deletions
    } else {
        Side::Additions
    };
    let input = LineInput {
        path: at.path.clone(),
        side,
        line: u32::try_from(at.line).unwrap_or(0),
    };
    let (path, side, line) = input.valid(s).ok_or("invalid position")?;
    let col = column_of(s, &path, side, line, &at.name).await;
    let col = col.ok_or_else(|| format!("{} isn't on line {line} of {path}", at.name))?;
    Ok(ColumnInput { at: input, col })
}

/// The files whose language servers answer `question` more exactly than nit's own reading: an
/// agent's question starts them. None when nit's reading is as good.
async fn exactly_for(s: &AppState, question: &Question) -> Option<Vec<String>> {
    match question {
        Question::Definition(at) | Question::Callers(at) | Question::Hover(at) => {
            Some(vec![at.path.clone()])
        }
        Question::References { .. } | Question::Impact => Some(s.changed_paths().await),
        Question::Symbols { .. }
        | Question::TokenDiff { .. }
        | Question::Restated { .. }
        | Question::Structural { .. } => None,
    }
}

/// A code question for an agent's tool, with the page's JSON answer. A question at a position
/// names the identifier instead of its column.
pub async fn intel(s: &Shared, question: Question) -> Result<Value, String> {
    let asked_at = match &question {
        Question::Definition(at) | Question::Callers(at) | Question::Hover(at) => {
            Some(column_for(s, at).await?)
        }
        _ => None,
    };
    let notes = match exactly_for(s, &question).await {
        Some(paths) => s.servers_for_agent(&paths).await,
        None => Vec::new(),
    };
    let answered = match (question, asked_at) {
        (Question::Definition(at), Some(asked)) => {
            let input = DefinitionInput {
                at: asked.at,
                name: Some(at.name),
                col: Some(asked.col),
            };
            as_json(definition_answer(s, &input).await)
        }
        (Question::Callers(_), Some(asked)) => as_json(ask_server(s, &asked, Ask::Callers).await),
        (Question::Hover(_), Some(asked)) => as_json(hover_answer(s, &asked).await),
        // Every question at a place has its column by now.
        (Question::Definition(_) | Question::Callers(_) | Question::Hover(_), None) => {
            Err(fail(400, "invalid position"))
        }
        (Question::References { name }, _) => as_json(references_answer(s, &name, None).await),
        (Question::Symbols { path, old }, _) => {
            let sides = SidesInput { path, prev: None };
            let input = SymbolsInput {
                sides,
                old: Some(old),
            };
            symbols(Arc::clone(s), input).await
        }
        (Question::TokenDiff { path }, _) => token_diff(Arc::clone(s), PathInput { path }).await,
        (Question::Restated { path }, _) => restated_answer(s, PathInput { path }).await,
        (
            Question::Structural {
                pattern,
                lang,
                within,
            },
            _,
        ) => structural_answer(s, &pattern, lang.as_deref(), within.as_deref()).await,
        (Question::Impact, _) => impact_answer(s).await,
    };
    let mut value = answered.map_err(|e| e.detail)?;
    if let (false, Some(answer)) = (notes.is_empty(), value.as_object_mut()) {
        let notes: Vec<String> = notes.iter().map(ToString::to_string).collect();
        answer.insert("intelNote".into(), json!(notes.join(" ")));
    }
    Ok(value)
}

/// A language server's places when it found some. Anything else (none, still loading, not
/// available) leaves the question to nit's own engine, and the reason is logged once.
pub(super) fn exact(
    answer: nit_lsp::code_intel::Answer<Vec<nit_lsp::code_intel::Place>>,
    what: &str,
) -> Option<Vec<nit_lsp::code_intel::Place>> {
    use nit_lsp::code_intel::Answer;
    match answer {
        Answer::Found(places) if !places.is_empty() => Some(places),
        Answer::Found(_) => None,
        Answer::NotReady => {
            term::warn(&format!(
                "{what} come from nit's own reading while the language server loads the project"
            ));
            None
        }
        Answer::Unavailable(why) => {
            term::warn(&format!("{what} come from nit's own reading: {why}"));
            None
        }
    }
}

fn labelled(found: Vec<Location>, source: FoundBy) -> Vec<Place> {
    found.into_iter().map(Place::found_by(source)).collect()
}

/// Where a name is used (`code.references`): on lines the diff changed and lines it didn't, and
/// in `text` the matches in files nit has no grammar for.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct References {
    name: String,
    changed: Vec<Place>,
    untouched: Vec<Place>,
    text: Vec<Place>,
    truncated: bool,
    source: FoundBy,
}

impl References {
    /// nit's own reading's answer.
    fn read(name: &str, uses: Uses) -> Self {
        let unsaid = |found: Vec<Location>| found.into_iter().map(Place::unsaid).collect();
        Self {
            name: name.to_owned(),
            changed: unsaid(uses.changed),
            untouched: unsaid(uses.untouched),
            text: unsaid(uses.text),
            truncated: uses.truncated,
            source: FoundBy::TreeSitter,
        }
    }

    /// A language server's references, split into lines the diff changed and lines it didn't.
    fn by_server(name: &str, found: Vec<Place>) -> Self {
        let (changed, untouched) = found.into_iter().partition(|p| p.at.changed);
        Self {
            name: name.to_owned(),
            changed,
            untouched,
            text: Vec::new(),
            truncated: false,
            source: FoundBy::Lsp,
        }
    }
}

/// Where code has a pattern's shape: `pattern`, and `lang` when the agent names one, in the files
/// `within` names (space-separated).
async fn structural_answer(
    s: &Shared,
    pattern: &str,
    lang: Option<&str>,
    within: Option<&str>,
) -> Answered {
    let patch = s.patch(false).await;
    let scope: Vec<String> = within
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    match s.nav.shaped(pattern, lang, &scope, &patch).await {
        Ok(found) => Ok(found),
        Err(why) => Err(fail(400, &why)),
    }
}

/// Where the page asked about a name: the line, and the column when it gave one.
type AskedAt<'a> = (&'a LineInput, Option<u32>);

/// The uses of `name` where the page asked about it, in a file only a language server reads: nit
/// finds no declaration there to ask about instead. Where the server gives none, the text matches
/// in files nit can't read, without the code of other languages. `None` for a file nit reads.
async fn references_here(
    s: &AppState,
    (at, col): AskedAt<'_>,
    name: &str,
    diff: &str,
) -> Option<References> {
    let (path, side, line) = at.valid(s)?;
    if !only_server_reads(s, &path).await {
        return None;
    }
    let found = places_here(s, col, (&path, side, line), name).await;
    let Some(places) = found else {
        let found = s.nav.references(name, diff).await;
        let text_only = Uses {
            text: found.text,
            truncated: found.truncated,
            ..Uses::default()
        };
        return Some(References::read(name, text_only));
    };
    let found = s.nav.locations(&places, diff, false).await;
    Some(References::by_server(name, labelled(found, FoundBy::Lsp)))
}

async fn places_here(
    s: &AppState,
    col: Option<u32>,
    (path, side, line): (&str, Side, u32),
    name: &str,
) -> Option<Vec<nit_lsp::code_intel::Place>> {
    // The base's lines are nobody's to read.
    let server = s
        .server_for(path)
        .await
        .filter(|_| side == Side::Additions)?;
    let col = match col {
        Some(col) => col,
        None => column_of(s, path, side, line, name).await?,
    };
    let answer = server.references(path, line, col).await;
    exact(answer, "References")
}

/// Where `name` is used; `at`, where the page asked about it.
async fn references_answer(s: &Shared, name: &str, at: Option<AskedAt<'_>>) -> Answer<References> {
    if !valid_name(name) {
        return Err(fail(400, "invalid name"));
    }
    let patch = s.patch(false).await;
    let here = match at {
        Some(at) => references_here(s, at, name, &patch).await,
        None => None,
    };
    if let Some(found) = here {
        return Ok(found);
    }
    let mut own = None;
    if let Some((path, line, col)) = only_declaration(s, name, &patch).await {
        if let Some(server) = s.server_for(&path).await {
            let answer = server.references(&path, line, col).await;
            if let Some(places) = exact(answer, "References") {
                // A server that sees only the open file (TypeScript with no tsconfig) finds the
                // uses in the declaring file alone: nit's reading, which finds the others,
                // answers instead.
                if places.iter().all(|p| p.path == path) {
                    let mine = s.nav.references(name, &patch).await;
                    if used_elsewhere(&mine, &path) {
                        own = Some(mine);
                    }
                }
                if own.is_none() {
                    let found = s.nav.locations(&places, &patch, false).await;
                    let found = declaration_marked(found, &path, line);
                    return Ok(References::by_server(name, labelled(found, FoundBy::Lsp)));
                }
            }
        }
    }
    let found = match own {
        Some(found) => found,
        None => s.nav.references(name, &patch).await,
    };
    Ok(References::read(name, found))
}

/// `code.references`.
pub(super) async fn references(s: Shared, input: ReferencesInput) -> Answer<References> {
    references_answer(&s, &input.name, Some((&input.at, input.col))).await
}

/// Where to ask a language server for `name`'s uses: the page names the identifier, not where it
/// is, so it is asked at its one declaration, when nit's own engine finds exactly one. With no
/// server on for the repository there is nobody to ask, and nothing to look for.
async fn only_declaration(s: &AppState, name: &str, patch: &str) -> Option<(String, u32, u32)> {
    if s.intel_live().await.is_empty() {
        return None;
    }
    let declared = s.nav.definition(name, "", Side::Additions, 1, patch).await;
    let [only] = declared.as_slice() else {
        return None;
    };
    Some((only.path.clone(), only.line, only.col))
}

/// A server's references with the declaration among them (it is asked for it) marked as one,
/// as nit's own reading marks it: a use is then told from the line that declares the name.
fn declaration_marked(mut found: Vec<Location>, path: &str, line: u32) -> Vec<Location> {
    for at in &mut found {
        if at.path == path && at.line == line {
            at.kind.get_or_insert("definition");
        }
    }
    found
}

/// Whether nit's reading of a name's uses finds one in code outside `path`.
fn used_elsewhere(found: &Uses, path: &str) -> bool {
    found
        .changed
        .iter()
        .chain(&found.untouched)
        .any(|place| place.path != path)
}

/// `search.text`: none for an empty query or one over 500 bytes.
pub(super) async fn search(s: Shared, input: SearchInput) -> Answer<Value> {
    let SearchInput {
        q: text,
        regex,
        case,
        after,
    } = input;
    if text.trim().is_empty() || text.len() > 500 {
        return Ok(json!({"matches": [], "truncated": false, "next": null}));
    }
    if after.as_ref().is_some_and(|a| a.len() > 200) {
        return Err(fail(400, "invalid cursor"));
    }
    let options = SearchOptions {
        regex: regex.unwrap_or(false),
        case_sensitive: case.unwrap_or(false),
        after,
    };
    Ok(s.nav.search(&text, options).await)
}

#[cfg(test)]
mod outside_tests {
    use super::*;

    /// A place in the checkout, on a changed line or not.
    pub(super) fn place(path: &str, line: u32, changed: bool) -> Location {
        Location {
            path: path.into(),
            line,
            col: 4,
            text: "act();".into(),
            in_diff: changed,
            changed,
            kind: None,
            snippet: None,
            snippet_start: None,
            side: None,
            removed: false,
        }
    }

    #[test]
    fn a_language_servers_references_have_the_shape_of_nits_own() {
        let found = vec![
            place("a.ts", 1, true),
            place("b.ts", 2, false),
            place("c.ts", 3, false),
        ];
        let r = References::by_server("act", labelled(found, FoundBy::Lsp));
        assert_eq!(
            json!(r),
            json!({
                "name": "act",
                "changed": [{"path": "a.ts", "line": 1, "col": 4, "text": "act();", "inDiff": true, "changed": true, "source": "lsp"}],
                "untouched": [
                    {"path": "b.ts", "line": 2, "col": 4, "text": "act();", "inDiff": false, "changed": false, "source": "lsp"},
                    {"path": "c.ts", "line": 3, "col": 4, "text": "act();", "inDiff": false, "changed": false, "source": "lsp"},
                ],
                "text": [], "truncated": false, "source": "lsp",
            })
        );
    }

    /// A server's references hold the declaration, since nit asks for it: it is marked as nit's
    /// own reading marks it, and nothing else is.
    #[test]
    fn the_declaration_among_a_servers_references_is_marked() {
        let mut declared = place("a.ts", 3, false);
        declared.kind = Some("definition");
        let found = vec![place("a.ts", 3, false), place("a.ts", 9, false)];
        let marked = declaration_marked(found, "a.ts", 3);
        assert_eq!(marked, vec![declared, place("a.ts", 9, false)]);
    }

    /// nit's own references say who found them once, for the whole answer, and none of their
    /// places does.
    #[test]
    fn nits_own_references_say_who_found_them_once() {
        let uses = Uses {
            changed: vec![place("a.ts", 1, true)],
            untouched: Vec::new(),
            text: vec![place("notes.conf", 2, false)],
            truncated: true,
        };
        assert_eq!(
            json!(References::read("act", uses)),
            json!({
                "name": "act",
                "changed": [{"path": "a.ts", "line": 1, "col": 4, "text": "act();", "inDiff": true, "changed": true}],
                "untouched": [],
                "text": [{"path": "notes.conf", "line": 2, "col": 4, "text": "act();", "inDiff": false, "changed": false}],
                "truncated": true, "source": "tree-sitter",
            })
        );
    }

    /// A definition answer names what was asked about and who read it: null for a file nobody
    /// could read, and a null name where there was nothing to ask about.
    #[test]
    fn a_definition_answer_names_the_name_and_who_read_it() {
        let found = Definitions::read("act".into(), vec![place("a.ts", 1, true)]);
        assert_eq!(
            json!(found),
            json!({
                "name": "act",
                "results": [{"path": "a.ts", "line": 1, "col": 4, "text": "act();", "inDiff": true, "changed": true, "source": "tree-sitter"}],
                "source": "tree-sitter",
            })
        );
        assert_eq!(
            json!(unread("act")),
            json!({"name": "act", "results": [], "source": null})
        );
    }

    /// What only a language server answers says why it has no places: still loading, or a note.
    #[test]
    fn a_servers_places_say_why_there_are_none() {
        assert_eq!(
            json!(ServerPlaces::none(None, true)),
            json!({"results": [], "source": null, "loading": true})
        );
        assert_eq!(
            json!(ServerPlaces::none(
                Some("needs a language server".into()),
                false
            )),
            json!({"results": [], "source": null, "note": "needs a language server"})
        );
    }

    /// A hover says who read it only when something was found; `loading` only after nit's own
    /// reading answered, `packages` only where a server answered.
    #[test]
    fn a_hover_says_who_read_it_when_it_found_something() {
        assert_eq!(
            json!(Hover::read(Some("`act`".into()), Some(false))),
            json!({"markdown": "`act`", "source": "tree-sitter", "loading": false})
        );
        assert_eq!(
            json!(Hover::read(None, None)),
            json!({"markdown": null, "source": null})
        );
        let by_server = Hover {
            markdown: Some("`act`".into()),
            source: Some(FoundBy::Lsp),
            loading: None,
            packages: Some(None),
            why: None,
        };
        assert_eq!(
            json!(by_server),
            json!({"markdown": "`act`", "source": "lsp", "packages": null})
        );
    }

    /// Why a server said nothing names the program and the package, and, for the TypeScript
    /// server with the packages installed, what would let it see the package.
    #[test]
    fn a_server_that_cant_see_a_package_is_named_with_what_would_help() {
        assert_eq!(
            why_unseen(Some("tsrs"), "typescript", "writeFileSync", "node:fs", true),
            "tsrs has nothing on `writeFileSync` (from `node:fs`): it can't see that package from \
             this file. A file outside every tsconfig gets no package types: add it to one, or try \
             typescript-language-server for this repo."
        );
        assert_eq!(
            why_unseen(
                Some("typescript-language-server"),
                "typescript",
                "join",
                "path",
                true
            ),
            "typescript-language-server has nothing on `join` (from `path`): it can't see that \
             package from this file. A file outside every tsconfig gets no package types: add it \
             to one."
        );
        assert_eq!(
            why_unseen(None, "go", "Println", "fmt", false),
            "The go language server has nothing on `Println` (from `fmt`): it can't see that \
             package from this file."
        );
    }

    /// Where the base stands: null conflicts when git can't say, null breaks when it hasn't moved.
    #[test]
    fn a_merge_check_is_null_where_nothing_is_known() {
        let check = MergeCheck {
            base: "main".into(),
            behind: 0,
            conflicts: None,
            breaks: None,
        };
        assert_eq!(
            json!(check),
            json!({"base": "main", "behind": 0, "conflicts": null, "breaks": null})
        );
    }

    #[test]
    fn around_a_line_is_clamped_to_the_file() {
        let text = "a\nb\nc\nd\ne";
        assert_eq!(around(text, 3, 1, 1), (2, "b\nc\nd".into()));
        assert_eq!(around(text, 1, 5, 0), (1, "a".into()));
        assert_eq!(around(text, 5, 0, 9), (5, "e".into()));
        assert_eq!(around(text, 99, 1, 1), (5, "e".into()));
    }

    #[test]
    fn an_outside_file_is_read_only_when_small_and_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.rs");
        std::fs::write(&ok, "pub fn x() {}\n").unwrap();
        assert!(outside_text(ok.to_str().unwrap()).is_some());
        let big = dir.path().join("big.rs");
        std::fs::write(
            &big,
            "x".repeat(usize::try_from(OUTSIDE_BYTES).unwrap() + 1),
        )
        .unwrap();
        assert!(outside_text(big.to_str().unwrap()).is_none());
        let binary = dir.path().join("b.rs");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        assert!(outside_text(binary.to_str().unwrap()).is_none());
        assert!(
            outside_text(dir.path().to_str().unwrap()).is_none(),
            "a folder"
        );
    }
}

#[cfg(test)]
mod op_tests {
    use std::sync::Arc;

    use super::*;
    use crate::server::state::for_tests;

    async fn review(dir: &std::path::Path) -> Shared {
        let root = dir.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        nit_repo::git::run(&root, ["init", "-q"]).await;
        for (key, value) in [("user.email", "t@t"), ("user.name", "t")] {
            nit_repo::git::run(&root, ["config", key, value]).await;
        }
        std::fs::write(root.join("a.rs"), "fn act() {}\n").unwrap();
        nit_repo::git::run(&root, ["add", "."]).await;
        nit_repo::git::run(&root, ["commit", "-qm", "a"]).await;
        std::fs::write(root.join("a.rs"), "fn act() {}\nfn more() { act(); }\n").unwrap();
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        for_tests(&root, &data).await
    }

    /// An agent's tool asks the same question the page does, and gets the same answer.
    #[tokio::test]
    async fn an_agents_question_is_answered_as_the_pages_request_is() {
        let dir = tempfile::tempdir().unwrap();
        let s = review(dir.path()).await;
        let sides = |old| SymbolsInput {
            sides: SidesInput {
                path: "a.rs".into(),
                prev: None,
            },
            old,
        };
        let page = symbols(Arc::clone(&s), sides(Some(false))).await.unwrap();
        assert_eq!(page["old"], Value::Null, "{page}");
        assert!(
            page["new"].as_array().is_some_and(|n| n.len() == 2),
            "{page}"
        );
        let asked = Question::Symbols {
            path: "a.rs".into(),
            old: false,
        };
        assert_eq!(intel(&s, asked).await.unwrap(), page);
        let both = symbols(Arc::clone(&s), sides(None)).await.unwrap();
        assert!(
            both["old"].is_array(),
            "the base's are asked for unless `old` is false"
        );

        let outside = PathInput {
            path: "../a.rs".into(),
        };
        let refused = token_diff(Arc::clone(&s), outside).await.unwrap_err();
        assert_eq!(refused.status, 400);
        let asked = Question::Definition(nit_ai::tools::At {
            path: "../a.rs".into(),
            line: 1,
            name: "act".into(),
            old: false,
        });
        assert_eq!(intel(&s, asked).await.unwrap_err(), "invalid position");
    }

    /// The limits the page's requests had: a commit by 7 to 64 hex digits, and no search for
    /// nothing.
    #[tokio::test]
    async fn a_request_keeps_its_limits() {
        let dir = tempfile::tempdir().unwrap();
        let s = review(dir.path()).await;
        let sha = |sha: &str| ShaInput { sha: sha.into() };
        assert_eq!(
            commit(Arc::clone(&s), sha("abc")).await.unwrap_err().status,
            400
        );
        assert_eq!(
            commit(Arc::clone(&s), sha("not-hex!"))
                .await
                .unwrap_err()
                .status,
            400
        );
        assert_eq!(
            commit(Arc::clone(&s), sha("abcdef1"))
                .await
                .unwrap_err()
                .status,
            404
        );
        let listed = commits(Arc::clone(&s), NoInput {}).await.unwrap();
        let head = &json!(listed)["commits"][0]["sha"];
        let one = commit(Arc::clone(&s), sha(head.as_str().unwrap()))
            .await
            .unwrap();
        assert_eq!(json!(one)["commit"]["sha"], *head);

        let find = |q: &str| FindInput { q: q.into() };
        let none: Vec<String> = Vec::new();
        assert_eq!(files(Arc::clone(&s), find(" ")).await.unwrap(), none);
        let long = find(&"a".repeat(201));
        assert_eq!(files(Arc::clone(&s), long).await.unwrap(), none);
        let nothing = SearchInput {
            q: " ".into(),
            regex: None,
            case: None,
            after: None,
        };
        assert_eq!(
            search(Arc::clone(&s), nothing).await.unwrap(),
            json!({"matches": [], "truncated": false, "next": null})
        );
        let far = SearchInput {
            q: "act".into(),
            regex: None,
            case: None,
            after: Some("x".repeat(201)),
        };
        assert_eq!(search(Arc::clone(&s), far).await.unwrap_err().status, 400);
        let at = LineInput {
            path: "a.rs".into(),
            side: Side::Additions,
            line: 0,
        };
        let refused = identifiers(Arc::clone(&s), at).await.unwrap_err();
        assert_eq!(refused.detail, "invalid position");
        let unnamed = ReferencesInput {
            name: "no-such name".into(),
            at: LineInput {
                path: "a.rs".into(),
                side: Side::Additions,
                line: 1,
            },
            col: None,
        };
        let refused = references(Arc::clone(&s), unnamed).await.unwrap_err();
        assert_eq!(refused.detail, "invalid name");
    }
}

#[cfg(test)]
mod tests {
    use super::doc_above;

    #[test]
    fn hover_keeps_the_comment_above_a_declaration_past_its_attributes() {
        let rust =
            "use x;\n\n/// Adds one.\n/// Never wraps.\n#[inline]\npub fn add(x: u32) -> u32 {\n";
        assert_eq!(doc_above(rust, 6), "Adds one.\nNever wraps.");
        let ts = "/**\n * The token.\n */\nexport function token() {}\n";
        assert_eq!(doc_above(ts, 4), "The token.");
        assert_eq!(doc_above("let a = 1;\nfn b() {}\n", 2), "");
        assert_eq!(doc_above("fn b() {}\n", 1), "");
    }

    /// A place outside the review reads as one in it, in camelCase, with no snippet when the file
    /// can't be read, and what the server knows of it under `outside`.
    #[test]
    fn an_outside_place_is_a_place_with_its_package() {
        let place = super::Place {
            at: super::outside_tests::place("~/.cargo/registry/serde/src/lib.rs", 3, false),
            source: Some(super::FoundBy::Lsp),
            outside: Some(super::Outside {
                id: 1,
                package: Some("serde".into()),
                version: None,
                hover: None,
            }),
        };
        assert_eq!(
            serde_json::json!(place),
            serde_json::json!({
                "path": "~/.cargo/registry/serde/src/lib.rs", "line": 3, "col": 4,
                "text": "act();", "inDiff": false, "changed": false, "source": "lsp",
                "outside": {"id": 1, "package": "serde", "version": null, "hover": null},
            })
        );
    }
}
