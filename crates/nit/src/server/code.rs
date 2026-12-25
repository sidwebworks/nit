//! Questions about the code: symbols, definitions, references, hover and search. A language
//! server answers when one is on for the file; nit's own reading answers otherwise.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use serde_json::{json, Value};

use super::api::{fail, ok, q, valid_name, ApiError, ApiResult, Q};
use super::state::{AppState, Shared};
use nit_app::conf::ConfigFile;
use nit_app::sync::lock;
use nit_app::term;
use nit_app::types::Side;
use nit_code::navigate::SearchOptions;
use nit_repo::git;

pub(super) async fn symbols(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let path = q(&query, "path");
    if !s.valid_path(path) {
        return Err(fail(400, "invalid path"));
    }
    let prev = query
        .get("prev")
        .map(String::as_str)
        .filter(|p| s.valid_path(p));
    ok(s.nav.symbols(path, prev, q(&query, "old") != "0").await)
}

pub(super) async fn files(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let query = q(&query, "q");
    if query.trim().is_empty() || query.len() > 200 {
        return ok(json!([]));
    }
    ok(s.nav.files(query).await)
}

pub(super) async fn token_diff(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let path = q(&query, "path");
    if !s.valid_path(path) {
        return Err(fail(400, "invalid path"));
    }
    let text = s.patch(false).await;
    ok(s.nav.token_diff(path, &text).await)
}

/// The SQL functions and views a file restates, against their earlier definitions
/// (`nit-code`, `navigate/restated.rs`).
pub(super) async fn restated(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let path = q(&query, "path");
    if !s.valid_path(path) {
        return Err(fail(400, "invalid path"));
    }
    let text = s.patch(false).await;
    ok(s.nav.restated(path, &text).await)
}

/// What the change can break: the declarations it changes or removes that lines it doesn't
/// touch still use (`nit-code`, `navigate/impact.rs`).
/// With a language server on for the repository, its references are the uses of each
/// declaration it can be asked about, once it has read the project: before that it answers
/// with the part it has read, which is no count of uses.
pub(super) async fn impact(State(s): State<Shared>) -> ApiResult {
    use nit_lsp::code_intel::{Answer, CodeIntel};
    use nit_lsp::Phase;
    let text = s.patch(false).await;
    let on = s.intel_live();
    if on.is_empty() {
        return ok(s.nav.impact(&text).await);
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
        let s = Arc::clone(&s);
        async move {
            let Some(server) = s.server_for(&path).await else {
                return Answer::Unavailable(String::new());
            };
            let references = || CodeIntel::references(&*server, &path, line, col);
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
    ok(s.nav.impact_exact(&text, ask).await)
}

/// How the review's base stands against it: the files a merge would conflict in
/// (`nit-repo`, `merge.rs`), and what it would break without a conflict (`nit-code`, `navigate/impact.rs`).
/// Read from commits: changes not committed yet are not part of the merge.
pub(super) async fn merge(State(s): State<Shared>) -> ApiResult {
    let check = nit_repo::merge::check(&s.root, &s.base, &s.merge_base()).await;
    let breaks = if check.theirs.is_empty() {
        Value::Null
    } else {
        let patch = s.patch(false).await;
        s.nav.merge_breaks(&patch, &check.theirs, &check.tip).await
    };
    ok(json!({
        "base": s.base,
        "behind": check.behind,
        "conflicts": check.conflicts,
        "breaks": breaks,
    }))
}

fn position(s: &AppState, query: &HashMap<String, String>) -> Option<(String, Side, u32)> {
    let path = q(query, "path");
    let side = match q(query, "side") {
        "additions" => Side::Additions,
        "deletions" => Side::Deletions,
        _ => return None,
    };
    let line: u32 = q(query, "line").parse().ok().filter(|l| *l >= 1)?;
    s.valid_path(path).then(|| (path.to_owned(), side, line))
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
fn unread(name: &str) -> Value {
    json!({"name": name, "results": [], "source": null})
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

pub(super) async fn identifiers(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let (path, side, line) = position(&s, &query).ok_or_else(|| fail(400, "invalid position"))?;
    let Some(words) = words(&s, &path, side, line).await else {
        return ok(s.nav.identifiers(&path, side, line).await);
    };
    let words = words
        .into_iter()
        .map(|(name, col)| json!({"name": name, "col": col}));
    ok(words.collect::<Vec<_>>())
}

pub(super) async fn definition(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let (path, side, line) = position(&s, &query).ok_or_else(|| fail(400, "invalid position"))?;
    // A name, or a column to read the identifier from (⌘-click on a token).
    let col = q(&query, "col").parse::<u32>().ok();
    let name = match query.get("name") {
        Some(name) => Some(name.clone()),
        None => match col {
            Some(col) => identifier_at(&s, &path, side, line, col).await,
            None => None,
        },
    };
    let Some(name) = name.filter(|n| valid_name(n)) else {
        return ok(json!({"name": null, "results": []}));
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
    } else if only_server_reads(&s, &path).await {
        return ok(unread(&name));
    } else {
        let results = labelled(
            s.nav.base_definition(&name, &path, line, &text).await,
            "tree-sitter",
        );
        return ok(json!({"name": name, "results": results, "source": "tree-sitter"}));
    };
    // A language server knows the working tree, not the base: only the new side goes to it.
    let server = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions);
    if let Some(server) = server {
        let col = match col {
            Some(col) => Some(col),
            None => column_of(&s, &path, side, line, &name).await,
        };
        if let Some(col) = col {
            let answer =
                nit_lsp::code_intel::CodeIntel::definition(&*server, &path, line, col).await;
            if let Some(places) = exact(answer, "Definitions") {
                let (inside, outside): (Vec<_>, Vec<_>) =
                    places.into_iter().partition(|p| p.outside.is_none());
                let mut results = labelled(s.nav.locations(&inside, &text, true).await, "lsp");
                for place in outside {
                    let found = outside_result(&s, &server, place).await;
                    if let Some(list) = results.as_array_mut() {
                        list.push(found);
                    }
                }
                return ok(json!({"name": name, "results": results, "source": "lsp"}));
            }
        }
    }
    if only_server_reads(&s, &path).await {
        return ok(unread(&name));
    }
    let results = labelled(
        s.nav.definition(&name, &path, side, line, &text).await,
        "tree-sitter",
    );
    ok(json!({"name": name, "results": results, "source": "tree-sitter"}))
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
) -> Value {
    use nit_lsp::code_intel::{Answer, CodeIntel};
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
        .and_then(|t| t.split('\n').nth(place.line.saturating_sub(1) as usize))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let snippet = text.as_deref().map(|t| around(t, place.line, 0, 14));
    let there = place.outside.unwrap_or_default();
    json!({
        "path": term::tilde(Path::new(&place.path)),
        "line": place.line,
        "col": place.col,
        "text": line_text,
        "inDiff": false,
        "changed": false,
        "snippet": snippet.as_ref().map(|(_, s)| s),
        "snippetStart": snippet.as_ref().map(|(n, _)| n),
        "source": "lsp",
        "outside": {
            "id": id,
            "package": there.package,
            "version": there.version,
            "hover": hover,
        },
    })
}

/// More of an outside definition's file, by the id its definition answer gave: up to
/// `OUTSIDE_AROUND` lines either side. Read-only; a file over 1 MB or not UTF-8 has no source.
pub(super) async fn outside(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let id: u64 = q(&query, "id")
        .parse()
        .map_err(|_| fail(400, "invalid id"))?;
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
    ok(json!({
        "path": term::tilde(Path::new(&place.path)),
        "line": place.line,
        "col": place.col,
        "package": there.package,
        "version": there.version,
        "start": start,
        "source": text.is_some().then_some(lines),
    }))
}

/// A package's card, from its registry. Only the page's ⌘-click asks; the registry is sent the
/// package's name and nothing else.
pub(super) async fn package(Query(query): Q) -> ApiResult {
    use nit_code::packages;
    let (eco, name) = (q(&query, "eco"), q(&query, "name"));
    if !packages::valid(eco, name) {
        return Err(fail(400, "That isn't a package name."));
    }
    packages::lookup(eco, name, q(&query, "spec"))
        .await
        .map_or_else(|e| Err(fail(502, e)), ok)
}

/// What the language server knows about the identifier at a column (its type, its docs) as
/// Markdown. A language server reads the working tree, not the base: on a removed line the name is
/// asked about where the change kept it, or, when the change took it away, its declaration in the
/// base is shown and says so. `null` when there is nothing to say, or nobody who could say it yet
/// (`loading`).
pub(super) async fn hover(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    use nit_lsp::code_intel::{Answer, CodeIntel};
    let (path, side, line) = position(&s, &query).ok_or_else(|| fail(400, "invalid position"))?;
    let col = q(&query, "col")
        .parse::<u32>()
        .map_err(|_| fail(400, "invalid column"))?;
    let (path, side, line, col) = match on_new_side(&s, &path, side, line, col).await {
        Moved::Here => (path, side, line, col),
        Moved::To(now, now_line, now_col) => (now, Side::Additions, now_line, now_col),
        Moved::Gone(name) => {
            let markdown = removed_hover(&s, &name, &path, line).await;
            let source = markdown.as_ref().map(|_| "tree-sitter");
            return ok(json!({"markdown": markdown, "source": source}));
        }
    };
    let mut loading = false;
    if let Some(server) = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions)
    {
        match server.hover(&path, line, col).await {
            Answer::Found(Some(markdown)) => {
                let packages = super::intel::packages_for(&s, &path).await;
                return ok(json!({"markdown": markdown, "source": "lsp", "packages": packages}));
            }
            Answer::Found(None) => return ok(json!({"markdown": null, "source": "lsp"})),
            Answer::NotReady => loading = true,
            Answer::Unavailable(_) => {}
        }
    }
    // nit's own reading: the declaration's first line, when exactly one is found.
    let markdown = hover_from_syntax(&s, &path, side, line, col).await;
    ok(
        json!({"markdown": markdown, "loading": loading, "source": markdown.as_ref().map(|_| "tree-sitter")}),
    )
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
    let [only] = found.as_array()?.as_slice() else {
        return None;
    };
    let at = only["path"].as_str().unwrap_or(path);
    let removed = only["removed"].as_bool().unwrap_or(false);
    let source = if removed {
        git::read_at_ref(&s.root, &s.merge_base(), at)
            .await
            .ok()
            .flatten()
    } else {
        git::read_working(&s.root, at).await
    };
    let card = signature_card(only, source.as_deref(), path)?;
    let note = if removed {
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
fn signature_card(found: &Value, source: Option<&str>, path: &str) -> Option<String> {
    let first = found["snippet"].as_str()?.lines().next()?.trim_end();
    let signature = first.strip_suffix('{').unwrap_or(first).trim_end();
    let at = found["path"].as_str().unwrap_or(path);
    let lang = nit_core::Lang::from_path(at).map_or("", |l| l.name());
    let start = found["snippetStart"].as_u64().unwrap_or(0);
    let docs = source
        .map(|text| doc_above(text, start))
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
    let [only] = found.as_array()?.as_slice() else {
        return None;
    };
    let at = only["path"].as_str().unwrap_or(path);
    let source = git::read_working(&s.root, at).await;
    signature_card(only, source.as_deref(), path)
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
async fn ask_server(s: &AppState, query: &HashMap<String, String>, ask: Ask) -> ApiResult {
    use nit_lsp::code_intel::{Answer, CodeIntel};
    let (path, side, line) = position(s, query).ok_or_else(|| fail(400, "invalid position"))?;
    let col = q(query, "col")
        .parse::<u32>()
        .map_err(|_| fail(400, "invalid column"))?;
    let (path, side, line, col) = match on_new_side(s, &path, side, line, col).await {
        Moved::Here => (path, side, line, col),
        Moved::To(now, now_line, now_col) => (now, Side::Additions, now_line, now_col),
        Moved::Gone(_) => {
            let note = "removed in this change: the branch has nothing to ask about";
            return ok(json!({"results": [], "source": null, "note": note}));
        }
    };
    let Some(server) = s
        .server_for(&path)
        .await
        .filter(|_| side == Side::Additions)
    else {
        return ok(json!({"results": [], "source": null, "note": "needs a language server"}));
    };
    let answer = match ask {
        Ask::TypeDefinition => server.type_definition(&path, line, col).await,
        Ask::Implementations => server.implementations(&path, line, col).await,
        Ask::Callers => server.incoming_calls(&path, line, col).await,
    };
    let places = match answer {
        Answer::Found(places) => places,
        Answer::NotReady => {
            return ok(json!({"results": [], "source": null, "loading": true}));
        }
        Answer::Unavailable(why) => return ok(json!({"results": [], "source": null, "note": why})),
    };
    let text = s.patch(false).await;
    let (inside, outside): (Vec<_>, Vec<_>) = places.into_iter().partition(|p| p.outside.is_none());
    let mut results = labelled(
        s.nav.locations(&inside, &text, ask != Ask::Callers).await,
        "lsp",
    );
    for place in outside {
        let found = outside_result(s, &server, place).await;
        if let Some(list) = results.as_array_mut() {
            list.push(found);
        }
    }
    ok(json!({"results": results, "source": "lsp"}))
}

pub(super) async fn type_definition(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    ask_server(&s, &query, Ask::TypeDefinition).await
}

pub(super) async fn implementations(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    ask_server(&s, &query, Ask::Implementations).await
}

pub(super) async fn callers(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    ask_server(&s, &query, Ask::Callers).await
}

/// A code question for an agent's tool: the page's own handler by name, and its JSON answer.
/// A question at a position may name the identifier instead of its column.
pub async fn intel(
    s: &Shared,
    what: &str,
    mut query: HashMap<String, String>,
) -> Result<Value, String> {
    if !query.contains_key("col") {
        if let (Some((path, side, line)), Some(name)) = (position(s, &query), query.get("name")) {
            let col = column_of(s, &path, side, line, name).await;
            let col = col.ok_or_else(|| format!("{name} isn't on line {line} of {path}"))?;
            query.insert("col".into(), col.to_string());
        }
    }
    // An agent's question about code starts the servers that can answer it exactly.
    let notes = if matches!(
        what,
        "definition" | "references" | "callers" | "hover" | "impact"
    ) {
        let paths = match query.get("path") {
            Some(path) => vec![path.clone()],
            None => nit_ai::guidelines::changed_paths(&s.patch(false).await),
        };
        let auto = ConfigFile::shared().get().config.ai.start_language_servers;
        let on = s.intel_on();
        super::intel::for_agent(&s.intel.now(), &s.root, &paths, &on, &s.agent_intel, auto).await
    } else {
        Vec::new()
    };
    let (state, query) = (State(Arc::clone(s)), Query(query));
    let answer = match what {
        "definition" => definition(state, query).await,
        "references" => references(state, query).await,
        "callers" => callers(state, query).await,
        "hover" => hover(state, query).await,
        "symbols" => symbols(state, query).await,
        "token_diff" => token_diff(state, query).await,
        "restated" => restated(state, query).await,
        "structural" => structural(state, query).await,
        "impact" => impact(state).await,
        _ => return Err(format!("no question {what}")),
    };
    let response = answer.map_err(|ApiError(_, why)| why)?;
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|e| e.to_string())?;
    let mut value: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    if let (false, Some(answer)) = (notes.is_empty(), value.as_object_mut()) {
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

/// Each location says which provider found it, so the page never shows one list from two.
fn labelled(mut results: Value, source: &str) -> Value {
    for r in results.as_array_mut().into_iter().flatten() {
        if let Some(r) = r.as_object_mut() {
            r.insert("source".into(), json!(source));
        }
    }
    results
}

/// A language server's references in the shape of nit's own answer, split into lines the diff
/// changed and lines it didn't: the page reads only those lists.
fn server_references(name: &str, results: Value) -> Value {
    let (changed, untouched): (Vec<Value>, Vec<Value>) = match results {
        Value::Array(results) => results
            .into_iter()
            .partition(|r| r["changed"].as_bool().unwrap_or(false)),
        _ => (Vec::new(), Vec::new()),
    };
    json!({
        "name": name, "changed": changed, "untouched": untouched, "text": [],
        "truncated": false, "source": "lsp",
    })
}

/// Where code has a pattern's shape: `pattern`, and `lang` when the agent names one.
pub(super) async fn structural(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let patch = s.patch(false).await;
    let lang = query.get("lang").map(String::as_str);
    let scope: Vec<String> = q(&query, "within")
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    match s
        .nav
        .shaped(q(&query, "pattern"), lang, &scope, &patch)
        .await
    {
        Ok(found) => ok(found),
        Err(why) => Err(fail(400, &why)),
    }
}

/// The uses of `name` where the page asked about it, in a file only a language server reads: nit
/// finds no declaration there to ask about instead. Where the server gives none, the text matches
/// in files nit can't read, without the code of other languages. `None` for a file nit reads.
async fn references_here(
    s: &AppState,
    query: &HashMap<String, String>,
    name: &str,
    diff: &str,
) -> Option<Value> {
    let (path, side, line) = position(s, query)?;
    if !only_server_reads(s, &path).await {
        return None;
    }
    let found = places_here(s, query, (&path, side, line), name).await;
    let Some(places) = found else {
        let mut found = s.nav.references(name, diff).await;
        found["name"] = json!(name);
        found["source"] = json!("tree-sitter");
        for other_languages in ["changed", "untouched"] {
            found[other_languages] = json!([]);
        }
        return Some(found);
    };
    let results = labelled(s.nav.locations(&places, diff, false).await, "lsp");
    Some(server_references(name, results))
}

async fn places_here(
    s: &AppState,
    query: &HashMap<String, String>,
    (path, side, line): (&str, Side, u32),
    name: &str,
) -> Option<Vec<nit_lsp::code_intel::Place>> {
    // The base's lines are nobody's to read.
    let server = s
        .server_for(path)
        .await
        .filter(|_| side == Side::Additions)?;
    let col = match q(query, "col").parse().ok() {
        Some(col) => col,
        None => column_of(s, path, side, line, name).await?,
    };
    let answer = nit_lsp::code_intel::CodeIntel::references(&*server, path, line, col).await;
    exact(answer, "References")
}

pub(super) async fn references(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let name = q(&query, "name");
    if !valid_name(name) {
        return Err(fail(400, "invalid name"));
    }
    let patch = s.patch(false).await;
    if let Some(found) = references_here(&s, &query, name, &patch).await {
        return ok(found);
    }
    // The page names the identifier, not where it is: the language server is asked at its one
    // declaration, when nit's own engine finds exactly one in a file the server serves.
    // With no server on for the repository there is nobody to ask, and nothing to look for.
    let declared = if s.intel_live().is_empty() {
        Value::Null
    } else {
        s.nav.definition(name, "", Side::Additions, 1, &patch).await
    };
    let mut own = None;
    if let [only] = declared.as_array().map_or_default(Vec::as_slice) {
        let at = (
            only["path"].as_str(),
            only["line"].as_u64(),
            only["col"].as_u64(),
        );
        if let (Some(path), Some(line), Some(col)) = at {
            if let Some(server) = s.server_for(path).await {
                let (line, col) = (
                    u32::try_from(line).unwrap_or(1),
                    u32::try_from(col).unwrap_or(0),
                );
                let answer =
                    nit_lsp::code_intel::CodeIntel::references(&*server, path, line, col).await;
                if let Some(places) = exact(answer, "References") {
                    // A server that sees only the open file (TypeScript with no tsconfig) finds
                    // the uses in the declaring file alone: nit's reading, which finds the
                    // others, answers instead.
                    if places.iter().all(|p| p.path == path) {
                        let mine = s.nav.references(name, &patch).await;
                        if used_elsewhere(&mine, path) {
                            own = Some(mine);
                        }
                    }
                    if own.is_none() {
                        let results =
                            labelled(s.nav.locations(&places, &patch, false).await, "lsp");
                        return ok(server_references(name, results));
                    }
                }
            }
        }
    }
    let mut found = match own {
        Some(found) => found,
        None => s.nav.references(name, &patch).await,
    };
    if let Some(found) = found.as_object_mut() {
        found.insert("name".into(), json!(name));
        let results = labelled(
            found.remove("results").unwrap_or_else(|| json!([])),
            "tree-sitter",
        );
        found.insert("results".into(), results);
        found.insert("source".into(), json!("tree-sitter"));
    }
    ok(found)
}

/// Whether nit's reading of a name's uses finds one in code outside `path`.
fn used_elsewhere(found: &Value, path: &str) -> bool {
    ["changed", "untouched"]
        .iter()
        .filter_map(|key| found[key].as_array())
        .flatten()
        .any(|place| place["path"].as_str().is_some_and(|p| p != path))
}

pub(super) async fn search(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let text = q(&query, "q");
    if text.trim().is_empty() || text.len() > 500 {
        return ok(json!({"matches": [], "truncated": false, "next": null}));
    }
    let after = query.get("after").cloned();
    if after.as_ref().is_some_and(|a| a.len() > 200) {
        return Err(fail(400, "invalid cursor"));
    }
    let options = SearchOptions {
        regex: q(&query, "regex") == "1",
        case_sensitive: q(&query, "case") == "1",
        after,
    };
    ok(s.nav.search(text, options).await)
}

/// A line of the base the change removed: its file there, and its line there.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Removed {
    path: String,
    line: u32,
    text: String,
}

/// The lines of `patch` the change removes that hold `text`, at most `limit`. The search reads
/// the folder as it is on disk, so these are the one part of the base it can't find: everything
/// else the base had at the branch's start is still on disk. Capitals in `text` make the match
/// exact, as in the search itself; without them case doesn't count.
fn removed_lines(patch: &str, text: &str, limit: usize) -> Vec<Removed> {
    let exact = text.chars().any(char::is_uppercase);
    let needle = if exact {
        text.to_owned()
    } else {
        text.to_lowercase()
    };
    let holds = |line: &str| {
        if exact {
            line.contains(&needle)
        } else {
            line.to_lowercase().contains(&needle)
        }
    };
    let (mut file, mut old, mut found) = (None::<&str>, 0u32, Vec::new());
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            file = None;
        } else if let Some(name) = line.strip_prefix("--- ") {
            // A new file's old side is /dev/null: it removes nothing.
            file = name.strip_prefix("a/");
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            old = hunk
                .split([',', ' '])
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        } else if old == 0 {
            // Before a file's first hunk: its header lines.
        } else if let Some(gone) = line.strip_prefix('-') {
            if let Some(path) = file.filter(|_| holds(gone)) {
                found.push(Removed {
                    path: path.to_owned(),
                    line: old,
                    text: gone.chars().take(400).collect(),
                });
                if found.len() == limit {
                    break;
                }
            }
            old += 1;
        } else if line.starts_with(' ') {
            old += 1;
        }
    }
    found
}

/// The lines the change removed from the base that hold the text: what a search of the folder
/// can't find, because they are no longer in it.
pub(super) async fn search_removed(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let text = q(&query, "q").trim();
    if text.len() < 3 || text.len() > 500 {
        return ok(json!([]));
    }
    let patch = s.patch(false).await;
    ok(json!(removed_lines(&patch, text, 20)))
}

#[cfg(test)]
mod removed_tests {
    use super::*;

    #[test]
    fn the_lines_a_change_removed_are_found_by_their_text_at_their_old_line() {
        let patch = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -10,4 +10,3 @@ fn x() {\n keep\n-let oldName = 1;\n-other\n+let newName = 1;\n keep\n\
diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+oldName here is added, not removed\n\
diff --git a/b.rs b/c.rs\nsimilarity index 90%\nrename from b.rs\nrename to c.rs\n--- a/b.rs\n+++ b/c.rs\n@@ -3 +3 @@\n-use OLDNAME;\n+use x;\n";
        let at = |found: &[Removed]| -> Vec<(String, u32)> {
            found.iter().map(|r| (r.path.clone(), r.line)).collect()
        };
        // No capitals: case doesn't count. A renamed file's line is at its old path.
        assert_eq!(
            at(&removed_lines(patch, "oldname", 20)),
            [("a.rs".to_owned(), 11), ("b.rs".to_owned(), 3)]
        );
        // Capitals make it exact, and an added line never counts.
        assert_eq!(
            at(&removed_lines(patch, "oldName", 20)),
            [("a.rs".to_owned(), 11)]
        );
        assert_eq!(removed_lines(patch, "oldname", 1).len(), 1);
        assert_eq!(removed_lines(patch, "newName", 20), []);
        // A header line that starts with - is not a removed line.
        assert_eq!(removed_lines(patch, "a/a.rs", 20), []);
    }
}

#[cfg(test)]
mod outside_tests {
    use super::*;

    #[test]
    fn a_language_servers_references_have_the_shape_of_nits_own() {
        let r = server_references(
            "act",
            json!([{"path": "a.ts", "changed": true}, {"path": "b.ts", "changed": false}, {"path": "c.ts"}]),
        );
        let paths = |key: &str| -> Vec<&str> {
            r[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["path"].as_str())
                .collect()
        };
        assert_eq!(paths("changed"), ["a.ts"]);
        assert_eq!(paths("untouched"), ["b.ts", "c.ts"]);
        assert_eq!(r["text"], json!([]));
        assert_eq!(r["source"], "lsp");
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
}
