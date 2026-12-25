//! Outline, definitions, references, search and token diffs for the page, and the search tools
//! an agent gets, over nit-core. Page results are returned
//! as the JSON the page reads.
//!
//! nit-core does the repo-wide work: fff's warm index finds candidate lines, and tree-sitter
//! confirms which are real definitions and which are identifiers rather than text in comments
//! or strings.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt, Shared};
use nit_core::{
    EngineError, Finder, GrepOptions, Lang, ModuleShape, Page, Symbol, IDENTIFIER_FIELDS as FIELDS,
};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::OnceCell;

use super::patch::{self, FileDiff, Kind};
use super::resolve;
use super::tokendiff::{self, TokenDiff};
use nit_app::sync::lock;
use nit_app::types::Side;

const SNIPPET_LINES: u32 = 15;
/// A file longer than this (in UTF-16 units, as the page counts) isn't parsed for its outline
/// or compared by token.
const MAX_FILE_CHARS: usize = 1_500_000;
/// Parsed files keep their source, so the cache is bounded by how much source it holds.
const MAX_PARSED_CHARS: u64 = 8_000_000;

fn too_big(text: &str) -> bool {
    text.len() > MAX_FILE_CHARS && text.encode_utf16().count() > MAX_FILE_CHARS
}

/// The longest start of `s` that is at most `n` UTF-16 units: JavaScript's `slice(0, n)`.
fn cut(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &s[..i];
        }
    }
    s
}

/// Engine work runs off the async threads, as it ran off JavaScript's.
/// The most places a structural search lists: the agent narrows with scope past it.
const MOST_SHAPED: usize = 400;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, EngineError> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// `Symbol` in `web/core/types.ts`.
fn symbol_json(s: &Symbol) -> Value {
    let mut v = json!({
        "name": s.name,
        "kind": s.kind,
        "line": s.line,
        "startCol": s.start_col,
        "endLine": s.end_line,
        "endCol": s.end_col,
        "nameLine": s.name_line,
        "nameCol": s.name_col,
    });
    if let Some(exported) = s.exported {
        v["exported"] = json!(exported);
    }
    v
}

/// One file read by nit-core: one parse for the symbols, one more (on first use) for its
/// identifiers.
pub struct Parsed {
    lang: Lang,
    source: String,
    symbols: Vec<Symbol>,
    /// `None` where the language has no outline query: the definitions are the outline.
    outline: Option<Vec<Symbol>>,
    shape: ModuleShape,
    /// (local, original) for names imported under another name (`nit_core::Analysis`).
    aliases: Vec<(String, String)>,
    ids: OnceCell<Ids>,
}

/// Every identifier, [`FIELDS`] numbers each (see `nit_core::identifiers`), and where each line
/// starts in the source.
struct Ids {
    table: Vec<u32>,
    line_starts: Vec<usize>,
}

impl Ids {
    fn text(&self, source: &str, entry: &[u32]) -> String {
        let row = entry[0] as usize;
        let (Some(&start), end) = (
            self.line_starts.get(row),
            self.line_starts
                .get(row + 1)
                .map_or(source.len(), |e| e - 1),
        ) else {
            return String::new();
        };
        let units: Vec<u16> = source[start..end]
            .encode_utf16()
            .skip(entry[1] as usize)
            .take(entry[2] as usize)
            .collect();
        String::from_utf16_lossy(&units)
    }

    /// The identifiers on 1-based `line`, in order.
    fn on(&self, line: u32) -> impl Iterator<Item = &[u32; FIELDS]> {
        let row = line.wrapping_sub(1);
        // Rows are sorted: the first identifier on or after the row, by binary search.
        let (mut lo, mut hi) = (0, self.table.len() / FIELDS);
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            if self.table[mid * FIELDS] < row {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        self.table[lo * FIELDS..]
            .as_chunks::<FIELDS>()
            .0
            .iter()
            .take_while(move |e| e[0] == row)
    }
}

/// The words of `text` that could be names, each with its column in UTF-16 units.
fn words_in(text: &str) -> Vec<(String, u32)> {
    let mut words = Vec::new();
    let (mut word, mut start, mut col) = (String::new(), 0, 0);
    for c in text.chars().chain(std::iter::once('\n')) {
        if c.is_alphanumeric() || c == '_' {
            if word.is_empty() {
                start = col;
            }
            word.push(c);
        } else if !word.is_empty() {
            let word = std::mem::take(&mut word);
            if !word.starts_with(|c: char| c.is_numeric()) {
                words.push((word, start));
            }
        }
        col += if c.len_utf16() == 2 { 2 } else { 1 };
    }
    words
}

fn content_hash(lang: Lang, source: &str) -> u64 {
    let mut h = DefaultHasher::new();
    lang.name().hash(&mut h);
    source.hash(&mut h);
    h.finish()
}

impl Parsed {
    /// # Errors
    /// When the grammar fails to load or the parse is abandoned.
    pub fn analyze(lang: Lang, source: String) -> Result<Self, EngineError> {
        let a = nit_core::analyze(&source, lang)?;
        Ok(Self {
            lang,
            symbols: a.definitions,
            outline: a.outline,
            shape: a.shape.unwrap_or_default(),
            aliases: a.aliases,
            source,
            ids: OnceCell::new(),
        })
    }

    pub fn outline(&self) -> &[Symbol] {
        self.outline.as_deref().unwrap_or(&self.symbols)
    }

    async fn ids(self: &Arc<Self>) -> &Ids {
        self.ids_by(nit_core::identifiers).await
    }

    /// The identifiers as `read` finds them. A pass that fails reads as no identifiers and is
    /// not kept, so the next asks again.
    async fn ids_by(
        self: &Arc<Self>,
        read: fn(&str, Lang) -> Result<Vec<u32>, EngineError>,
    ) -> &Ids {
        static NONE: Ids = Ids {
            table: Vec::new(),
            line_starts: Vec::new(),
        };
        self.ids
            .get_or_try_init(|| async {
                let me = Arc::clone(self);
                blocking(move || {
                    let table = read(&me.source, me.lang)?;
                    let line_starts = std::iter::once(0)
                        .chain(me.source.match_indices('\n').map(|(i, _)| i + 1))
                        .collect();
                    Ok(Ids { table, line_starts })
                })
                .await
            })
            .await
            .unwrap_or(&NONE)
    }

    pub async fn identifier_at(self: &Arc<Self>, line: u32, col: u32) -> Option<String> {
        let ids = self.ids().await;
        let mut on = ids.on(line).take_while(|e| e[1] <= col);
        on.find(|e| col < e[1] + e[2])
            .map(|e| ids.text(&self.source, e))
    }

    /// Every identifier on the line with its column, in order: a name used twice is there twice,
    /// so a pointer on either one finds it.
    pub async fn identifiers_on_line(self: &Arc<Self>, line: u32) -> Vec<(String, u32)> {
        let ids = self.ids().await;
        ids.on(line)
            .map(|e| (ids.text(&self.source, e), e[1]))
            .collect()
    }

    /// For `ns.name` on the line, `ns`.
    pub async fn namespace_of(self: &Arc<Self>, line: u32, name: &str) -> Option<String> {
        let ids = self.ids().await;
        let entry = ids
            .on(line)
            .find(|e| e[3] != 0 && ids.text(&self.source, &e[..]) == name)?;
        let at = (entry[3] as usize - 1) * FIELDS;
        ids.table
            .get(at..at + FIELDS)
            .map(|ns| ids.text(&self.source, ns))
    }

    /// The last import of `local` (a later one wins, as in a JavaScript Map).
    fn import(&self, local: &str) -> Option<&nit_core::Import> {
        self.shape.imports.iter().rev().find(|i| i.local == local)
    }

    /// Whether the module brings `name` in from another: an import of it, or an
    /// `export { name } from` that passes it on. In Python and Rust, an import statement that
    /// names it or takes everything (`*`).
    fn brings_in(&self, name: &str) -> bool {
        if !is_js(self.lang) {
            return import_statements(&self.source, self.lang)
                .iter()
                .any(|(_, _, text)| text.contains('*') || has_word(text, name));
        }
        self.import(name).is_some()
            || self.shape.reexports.iter().any(|r| {
                r.names
                    .as_ref()
                    .is_some_and(|names| names.iter().any(|(_, imported)| imported == name))
            })
    }

    /// Whether `line` is in an import statement (`import`, `export … from`, Python's
    /// `from … import (…)`, Rust's `use`); in another language, whether it starts like one.
    fn imports_on(&self, line: u32) -> bool {
        let within = |(first, last): (u32, u32)| (first..=last).contains(&line);
        if is_js(self.lang) {
            return self.shape.import_lines.iter().copied().any(within);
        }
        if matches!(self.lang, Lang::Python | Lang::Rust) {
            let statements = import_statements(&self.source, self.lang);
            return statements.iter().map(|(a, b, _)| (*a, *b)).any(within);
        }
        let text = self.source.split('\n').nth(line.saturating_sub(1) as usize);
        let text = text.unwrap_or_default().trim_start();
        [
            "use ",
            "import ",
            "from ",
            "#include",
            "require ",
            "require_relative ",
        ]
        .iter()
        .any(|start| text.starts_with(start))
    }
}

const fn is_js(lang: Lang) -> bool {
    matches!(lang, Lang::TypeScript | Lang::Tsx | Lang::JavaScript)
}

/// Whether `text` holds `name` as a whole word.
fn has_word(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(word)
            && !text[at + name.len()..].chars().next().is_some_and(word)
    })
}

/// A Python or Rust file's import statements, `(first line, last line, text)`: Python's
/// `import …` and `from … import …` (a parenthesized list or a `\` runs on), Rust's `use …;`.
fn import_statements(source: &str, lang: Lang) -> Vec<(u32, u32, String)> {
    let starts = |t: &str| match lang {
        Lang::Python => t.starts_with("import ") || t.starts_with("from "),
        // `use`, `pub use`, `pub(crate) use`.
        Lang::Rust => {
            let t = t.strip_prefix("pub").map_or(t, |rest| {
                rest.strip_prefix('(')
                    .and_then(|r| r.split_once(')'))
                    .map_or(rest, |(_, after)| after)
                    .trim_start()
            });
            t.starts_with("use ")
        }
        _ => false,
    };
    let ends = |all: &str| match lang {
        Lang::Rust => all.contains(';'),
        _ => all.matches('(').count() <= all.matches(')').count() && !all.ends_with('\\'),
    };
    let lines: Vec<&str> = source.split('\n').collect();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < lines.len() {
        if !starts(lines[at].trim_start()) {
            at += 1;
            continue;
        }
        let first = at;
        let mut text = lines[at].trim_end().to_owned();
        while !ends(&text) && at + 1 < lines.len() {
            at += 1;
            text.push(' ');
            text.push_str(lines[at].trim());
        }
        let line = |i: usize| u32::try_from(i + 1).unwrap_or(u32::MAX);
        out.push((line(first), line(at), text));
        at += 1;
    }
    out
}

fn last<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// `Location` in `web/core/types.ts`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    path: String,
    line: u32,
    col: u32,
    text: String,
    in_diff: bool,
    changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet_start: Option<u32>,
}

/// Which files are in the diff, and which of their lines it added or changed.
struct DiffInfo {
    files: Vec<FileDiff>,
    /// In patch order.
    names: Vec<String>,
    added: HashMap<String, HashSet<u32>>,
    /// Token diffs already worked out for this patch, by path: the page asks again each time a
    /// file is shown, and a new patch is a new `DiffInfo`.
    token_diffs: Mutex<HashMap<String, Value>>,
    /// What this patch can break, once worked out (`impact.rs`): by name and syntax, and with
    /// the language servers' answers once they have all given one.
    impact: OnceCell<impact::Impact>,
    impact_exact: OnceCell<Value>,
    /// The language servers' references for a changed declaration, by its place, once one has
    /// given them: a later question goes on from where the last one's time ran out.
    exact_places: Mutex<HashMap<(String, u32, u32), Vec<nit_lsp::code_intel::Place>>>,
}

impl DiffInfo {
    fn location(&self, path: &str, line: u32, col: u32, text: &str) -> Location {
        let added = self.added.get(path);
        Location {
            path: path.to_owned(),
            line,
            col,
            text: text.trim().to_owned(),
            in_diff: added.is_some(),
            changed: added.is_some_and(|a| a.contains(&line)),
            kind: None,
            snippet: None,
            snippet_start: None,
        }
    }

    fn definition(&self, path: &str, sym: &Symbol, text: &str) -> Location {
        let lines: Vec<&str> = text.split('\n').collect();
        let line_text = lines
            .get(sym.name_line.wrapping_sub(1) as usize)
            .copied()
            .unwrap_or("");
        let end = sym.end_line.min(sym.line + SNIPPET_LINES - 1) as usize;
        let start = (sym.line.saturating_sub(1) as usize).min(lines.len());
        Location {
            kind: Some(sym.kind),
            snippet: Some(lines[start..end.clamp(start, lines.len())].join("\n")),
            snippet_start: Some(sym.line),
            ..self.location(path, sym.name_line, sym.name_col, line_text)
        }
    }
}

/// A declaration found by following imports.
struct Found {
    path: String,
    sym: Symbol,
    file: Arc<Parsed>,
}

fn line_count(text: &str) -> u32 {
    u32::try_from(text.matches('\n').count() + 1).unwrap_or(u32::MAX)
}

fn module_top(path: String, file: Arc<Parsed>) -> Found {
    let sym = Symbol {
        name: path.rsplit('/').next().unwrap_or(&path).to_owned(),
        kind: "module",
        line: 1,
        start_col: 0,
        end_line: SNIPPET_LINES.min(line_count(&file.source)),
        end_col: 0,
        name_line: 1,
        name_col: 0,
        exported: None,
    };
    Found { path, sym, file }
}

static TEST_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(^|[/.])(tests?|specs?|__tests__|__mocks__|fixtures?)([/.]|$)").ok()
});

fn is_test(path: &str) -> bool {
    TEST_PATH.as_ref().is_some_and(|re| re.is_match(path))
}

/// File path to hunk indexes.
type NoiseHunks = BTreeMap<String, BTreeSet<usize>>;

/// The files an agent's search leaves out, by repo-relative path: the guideline files a pull
/// request may have rewritten, whose rules the agent reads from the base branch instead.
pub type Hidden = fn(&str) -> bool;

/// The limits on an agent's searches.
const AGENT_GREP: GrepOptions = GrepOptions {
    regex: false,
    smart_case: true,
    offset: 0,
    page_size: 60,
    max_matches_per_file: 8,
    time_budget_ms: 3000,
    context: 0,
    classify_definitions: true,
};

pub struct Navigator {
    root: PathBuf,
    /// The repo root may be reached through a symlink; resolved imports are real paths.
    real_root: PathBuf,
    /// The old side of every file. It moves when the base is merged in, or fetched and rebased on.
    merge_base: Mutex<Arc<str>>,
    finder: Arc<Finder>,
    /// Searches wait for the index (at most ten seconds, once): one made earlier can miss files.
    ready: Shared<BoxFuture<'static, bool>>,
    /// Parsed files by their content's hash, weighed by the source they hold.
    parsed: moka::future::Cache<u64, Arc<Parsed>>,
    /// The last patch read, and what it says.
    diff: Mutex<Option<(String, Arc<DiffInfo>)>>,
    noise: Mutex<Option<(String, NoiseHunks)>>,
    /// Import resolution, with its cache of the file system: cleared with each new patch, so an
    /// answer never comes from an older tree.
    resolver: resolve::Imports,
}

/// Search options from `/api/search`.
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub after: Option<String>,
}

impl Navigator {
    /// Opens the file index for `root`; `merge_base` is the old side of every file.
    ///
    /// # Errors
    /// When the index cannot be opened.
    pub async fn open(root: &Path, merge_base: &str) -> anyhow::Result<Self> {
        let name = root
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("not a UTF-8 path: {}", root.display()))?;
        let finder = Arc::new(Finder::open(name)?);
        let real_root = tokio::fs::canonicalize(root).await?;
        let waiting = Arc::clone(&finder);
        let ready =
            tokio::task::spawn_blocking(move || waiting.wait_until_ready(Duration::from_secs(10)))
                .map(|r| r.unwrap_or(false))
                .boxed()
                .shared();
        Ok(Self {
            root: root.to_owned(),
            real_root,
            merge_base: Mutex::new(merge_base.into()),
            finder,
            ready,
            parsed: moka::future::Cache::builder()
                .max_capacity(MAX_PARSED_CHARS)
                .weigher(|_: &u64, p: &Arc<Parsed>| {
                    u32::try_from(p.source.len()).unwrap_or(u32::MAX)
                })
                .build(),
            diff: Mutex::new(None),
            noise: Mutex::new(None),
            resolver: resolve::Imports::new(),
        })
    }

    /// The commit the change is read against.
    #[must_use]
    pub fn merge_base(&self) -> Arc<str> {
        Arc::clone(&lock(&self.merge_base))
    }

    /// Reads the change against `to` from now on. What is kept is keyed by the patch or by a
    /// file's text, so nothing read against the old one answers for the new.
    pub fn move_merge_base(&self, to: &str) {
        *lock(&self.merge_base) = to.into();
    }

    /// A file as a commit other than the merge base has it.
    #[cfg(not(test))]
    async fn source_at(&self, path: &str, git_ref: &str) -> Option<String> {
        nit_repo::git::read_at_ref(&self.root, git_ref, path)
            .await
            .ok()
            .flatten()
    }

    #[cfg(test)]
    #[allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the real read's signature"
    )]
    async fn source_at(&self, path: &str, git_ref: &str) -> Option<String> {
        tests::read(&self.root, git_ref, path, Side::Deletions)
    }

    #[cfg(not(test))]
    async fn source(&self, path: &str, side: Side) -> Option<String> {
        use nit_repo::git;
        match side {
            Side::Deletions => git::read_at_ref(&self.root, &self.merge_base(), path)
                .await
                .ok()
                .flatten(),
            Side::Additions => git::read_working(&self.root, path).await,
        }
    }

    // Tests read files themselves: the git module is another area's.
    #[cfg(test)]
    #[allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the real read's signature"
    )]
    async fn source(&self, path: &str, side: Side) -> Option<String> {
        tests::read(&self.root, &self.merge_base(), path, side)
    }

    async fn parse(&self, path: &str, source: String) -> Option<Arc<Parsed>> {
        let lang = Lang::from_path(path)?;
        if too_big(&source) {
            return None;
        }
        let hash = content_hash(lang, &source);
        if let Some(hit) = self.parsed.get(&hash).await {
            // Two texts with one hash: this one is parsed on its own, not cached.
            if hit.source != source {
                return blocking(move || Parsed::analyze(lang, source))
                    .await
                    .ok()
                    .map(Arc::new);
            }
            return Some(hit);
        }
        // Requests for one file at once (outline and token diff, say) parse it once.
        let parse = async move {
            blocking(move || Parsed::analyze(lang, source))
                .await
                .map(Arc::new)
        };
        self.parsed.try_get_with(hash, parse).await.ok()
    }

    async fn parsed(&self, path: &str, side: Side) -> Option<Arc<Parsed>> {
        let source = self.source(path, side).await?;
        self.parse(path, source).await
    }

    fn diff_info(&self, patch: &str) -> Arc<DiffInfo> {
        let mut cached = lock(&self.diff);
        if let Some((key, info)) = cached.as_ref() {
            if key == patch {
                return Arc::clone(info);
            }
        }
        // The tree changed: what the resolver saw of it may not hold.
        self.resolver.clear();
        let files = patch::parse(patch);
        let mut added = HashMap::new();
        let mut names = Vec::new();
        for f in &files {
            if added
                .insert(
                    f.name.clone(),
                    patch::changed_lines(f).0.into_iter().collect(),
                )
                .is_none()
            {
                names.push(f.name.clone());
            }
        }
        let info = Arc::new(DiffInfo {
            files,
            names,
            added,
            token_diffs: Mutex::new(HashMap::new()),
            impact: OnceCell::new(),
            impact_exact: OnceCell::new(),
            exact_places: Mutex::default(),
        });
        *cached = Some((patch.to_owned(), Arc::clone(&info)));
        info
    }

    /// A file's changes compared by syntax token, or `None` where nit can't read one side of it.
    async fn token_diff_of(&self, file: &FileDiff) -> Option<TokenDiff> {
        if matches!(file.kind, Kind::New | Kind::Deleted) {
            return None;
        }
        let (added, removed) = patch::changed_lines(file);
        if added.is_empty() || removed.is_empty() {
            return None;
        }
        let old_path = file.prev_name.clone().unwrap_or_else(|| file.name.clone());
        let old = self.source(&old_path, Side::Deletions).await?;
        let now = self.source(&file.name, Side::Additions).await?;
        // A file too big for the outline is too big to compare by token as well.
        if too_big(&old) || too_big(&now) {
            return None;
        }
        let file = file.clone();
        blocking(move || {
            Ok(tokendiff::token_diff(
                &file,
                (&old_path, &old),
                (&file.name, &now),
            ))
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn symbols(&self, path: &str, prev: Option<&str>, include_old: bool) -> Value {
        let old = async {
            if include_old {
                self.parsed(prev.unwrap_or(path), Side::Deletions).await
            } else {
                None
            }
        };
        let (now, old) = tokio::join!(self.parsed(path, Side::Additions), old);
        let outline = |p: Option<Arc<Parsed>>| {
            p.map(|p| p.outline().iter().map(symbol_json).collect::<Vec<_>>())
        };
        json!({"new": outline(now), "old": outline(old)})
    }

    /// Files anywhere in the repo by fuzzy name or path, for the palette. Best matches first.
    pub async fn files(&self, query: &str) -> Value {
        self.ready.clone().await;
        let (finder, query) = (Arc::clone(&self.finder), query.to_owned());
        let hits = blocking(move || finder.files(&query, 40))
            .await
            .unwrap_or_default();
        json!(hits.into_iter().map(|f| f.path).collect::<Vec<_>>())
    }

    /// `TokenDiff` for one file of `patch`, or null where nit has no grammar for the file, or one
    /// side can't be read: the page keeps its word diff.
    #[allow(clippy::similar_names, reason = "the server's names")]
    pub async fn token_diff(&self, path: &str, patch: &str) -> Value {
        let info = self.diff_info(patch);
        if let Some(done) = lock(&info.token_diffs).get(path) {
            return done.clone();
        }
        let Some(file) = info.files.iter().rev().find(|f| f.name == path) else {
            return Value::Null;
        };
        let diff = self
            .token_diff_of(file)
            .await
            .and_then(|d| serde_json::to_value(d).ok())
            .unwrap_or(Value::Null);
        lock(&info.token_diffs).insert(path.to_owned(), diff.clone());
        diff
    }

    /// For each file, the hunks (by index) whose changes are only the noise kinds in `hide`: a
    /// call reflowed over more lines, a trailing comma, imports in another order. Only files
    /// with a likely hunk are compared.
    pub async fn noise_hunks(
        &self,
        patch: &str,
        hide: &[&str],
    ) -> BTreeMap<String, BTreeSet<usize>> {
        let key = format!("{}\0{patch}", hide.join(","));
        if let Some((k, noise)) = lock(&self.noise).as_ref() {
            if *k == key {
                return noise.clone();
            }
        }
        let mut out = BTreeMap::new();
        for file in patch::parse(patch) {
            let likely = tokendiff::noise_candidates(&file);
            if likely.is_empty() {
                continue;
            }
            let confirmed = self
                .token_diff_of(&file)
                .await
                .map_or_default(|d| tokendiff::noise_hunks(&d, hide));
            let hunks: BTreeSet<usize> = likely
                .into_iter()
                .filter(|h| confirmed.contains(h))
                .collect();
            if !hunks.is_empty() {
                out.insert(file.name, hunks);
            }
        }
        *lock(&self.noise) = Some((key, out.clone()));
        out
    }

    pub async fn identifiers(&self, path: &str, side: Side, line: u32) -> Value {
        let Some(p) = self.parsed(path, side).await else {
            return json!([]);
        };
        let ids = p.identifiers_on_line(line).await;
        json!(ids
            .into_iter()
            .map(|(name, col)| json!({"name": name, "col": col}))
            .collect::<Vec<_>>())
    }

    pub async fn identifier_at(
        &self,
        path: &str,
        side: Side,
        line: u32,
        col: u32,
    ) -> Option<String> {
        self.parsed(path, side)
            .await?
            .identifier_at(line, col)
            .await
    }

    /// The words on a line of a file nit has no grammar for, with their columns: what a language
    /// server can be asked about. Letters, digits and `_` only: where a language allows more in a
    /// name (`foo-bar` in Nix), each part still stands inside it, so the server finds the whole.
    pub async fn words(&self, path: &str, side: Side, line: u32) -> Vec<(String, u32)> {
        let Some(source) = self.source(path, side).await.filter(|s| !too_big(s)) else {
            return Vec::new();
        };
        let line = line.saturating_sub(1) as usize;
        words_in(source.split('\n').nth(line).unwrap_or_default())
    }

    /// The real path an import specifier names, relative to the repo, when it is inside it.
    fn resolve_spec(&self, from: &str, spec: &str) -> Option<String> {
        let target = self.resolver.resolve(spec, &self.root.join(from))?;
        [&self.root, &self.real_root]
            .iter()
            .find_map(|base| target.strip_prefix(base).ok()?.to_str().map(str::to_owned))
    }

    /// A name as `path` exports it in the working tree: declared there, renamed by
    /// `export { a as b }`, or re-exported from elsewhere.
    fn exported<'a>(
        &'a self,
        path: String,
        name: String,
        seen: &'a mut HashSet<String>,
    ) -> BoxFuture<'a, Option<Found>> {
        self.exported_on(path, name, Side::Additions, seen)
    }

    /// `exported`, on one side of the diff: the base's exports are followed through the base.
    fn exported_on<'a>(
        &'a self,
        path: String,
        name: String,
        side: Side,
        seen: &'a mut HashSet<String>,
    ) -> BoxFuture<'a, Option<Found>> {
        async move {
            if seen.len() > 40 || !seen.insert(format!("{path}#{name}")) {
                return None;
            }
            let file = self.parsed(&path, side).await?;
            if name == "default" {
                let d = file.shape.default_export.as_ref()?;
                if let Some(local) = &d.name {
                    return self.local(path, local.clone(), side, seen).await;
                }
                let sym = Symbol {
                    name: "default".into(),
                    kind: "default",
                    line: d.line,
                    start_col: 0,
                    end_line: (d.line + SNIPPET_LINES - 1).min(line_count(&file.source)),
                    end_col: 0,
                    name_line: d.line,
                    name_col: 0,
                    exported: None,
                };
                return Some(Found { path, sym, file });
            }
            if let Some(sym) = file.symbols.iter().find(|s| s.name == name) {
                return Some(Found {
                    path,
                    sym: sym.clone(),
                    file,
                });
            }
            if let Some(renamed) = last(&file.shape.local_exports, &name) {
                if let Some(found) = self
                    .local(path.clone(), renamed.to_owned(), side, seen)
                    .await
                {
                    return Some(found);
                }
            }
            for re in &file.shape.reexports {
                let Some(target) = self.resolve_spec(&path, &re.spec) else {
                    continue;
                };
                if re.namespace.as_deref() == Some(name.as_str()) {
                    if let Some(t) = self.parsed(&target, side).await {
                        return Some(module_top(target, t));
                    }
                    continue;
                }
                // `export *` passes every name through.
                let original = match &re.names {
                    Some(names) => last(names, &name),
                    None => Some(name.as_str()),
                };
                let Some(original) = original else { continue };
                if let Some(found) = self
                    .exported_on(target, original.to_owned(), side, seen)
                    .await
                {
                    return Some(found);
                }
            }
            None
        }
        .boxed()
    }

    /// A name inside `path`: declared there, or imported (then followed to where it's declared,
    /// on the same side: an import of the base is followed through the base).
    fn local<'a>(
        &'a self,
        path: String,
        name: String,
        side: Side,
        seen: &'a mut HashSet<String>,
    ) -> BoxFuture<'a, Option<Found>> {
        async move {
            let file = self.parsed(&path, side).await?;
            if let Some(sym) = file.symbols.iter().find(|s| s.name == name) {
                return Some(Found {
                    path,
                    sym: sym.clone(),
                    file,
                });
            }
            let binding = file.import(&name)?;
            let target = self.resolve_spec(&path, &binding.spec)?;
            if binding.imported == "*" {
                let t = self.parsed(&target, side).await?;
                return Some(module_top(target, t));
            }
            self.exported_on(target, binding.imported.clone(), side, seen)
                .await
        }
        .boxed()
    }

    /// Follows the import of `name` used on a line (including `ns.name` for `import * as ns`).
    async fn through_imports(
        &self,
        name: &str,
        path: &str,
        side: Side,
        line: u32,
    ) -> Option<Found> {
        let file = self.parsed(path, side).await?;
        let ns = file.namespace_of(line, name).await;
        if let Some(binding) = ns
            .and_then(|ns| file.import(&ns))
            .filter(|b| b.imported == "*")
        {
            let target = self.resolve_spec(path, &binding.spec)?;
            return self
                .exported_on(target, name.to_owned(), side, &mut HashSet::new())
                .await;
        }
        if file.import(name).is_some() {
            return self
                .local(path.to_owned(), name.to_owned(), side, &mut HashSet::new())
                .await;
        }
        None
    }

    /// The `Location`s defining `name`, nearest to `from` first. An imported name is followed
    /// through its import to the one place it's declared. Otherwise: the current file first,
    /// then files in the diff, then nearest by path.
    /// Places a [`CodeIntel`](nit_lsp::code_intel::CodeIntel) provider gave, as the page's
    /// locations: a place that names a declaration gets its kind and snippet, as nit's own
    /// definitions do.
    pub async fn locations(
        &self,
        places: &[nit_lsp::code_intel::Place],
        patch: &str,
        definitions: bool,
    ) -> Value {
        let info = self.diff_info(patch);
        let mut out = Vec::new();
        // A server's answer names the same few files many times: each is read once.
        let mut files: HashMap<&str, Result<Arc<Parsed>, String>> = HashMap::new();
        for place in places {
            if !files.contains_key(place.path.as_str()) {
                let file = match self.parsed(&place.path, Side::Additions).await {
                    Some(file) => Ok(file),
                    // Not a language nit reads: the line's text is all there is.
                    None => Err(self
                        .source(&place.path, Side::Additions)
                        .await
                        .unwrap_or_default()),
                };
                files.insert(&place.path, file);
            }
            let (file, text) = match &files[place.path.as_str()] {
                Ok(file) => (Some(file), file.source.as_str()),
                Err(text) => (None, text.as_str()),
            };
            let declared = file.filter(|_| definitions).and_then(|file| {
                file.symbols
                    .iter()
                    .find(|s| s.name_line == place.line && s.name_col == place.col)
            });
            let line = text
                .split('\n')
                .nth(place.line.saturating_sub(1) as usize)
                .unwrap_or("");
            out.push(declared.map_or_else(
                || info.location(&place.path, place.line, place.col, line),
                |sym| info.definition(&place.path, sym, text),
            ));
        }
        serde_json::to_value(out).unwrap_or_else(|_| json!([]))
    }

    /// The column of `name` on `line`, when the page named the identifier rather than pointing at it.
    pub async fn column_of(&self, path: &str, side: Side, line: u32, name: &str) -> Option<u32> {
        let file = self.parsed(path, side).await?;
        file.identifiers_on_line(line)
            .await
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, col)| col)
    }

    #[allow(clippy::similar_names, reason = "the server's names")]
    pub async fn definition(
        &self,
        name: &str,
        path: &str,
        side: Side,
        line: u32,
        patch: &str,
    ) -> Value {
        let info = self.diff_info(patch);
        // A local of the function around the line shadows anything of the same name, unless the
        // name there is only ever a member (`obj.helper`, `$this->helper`, `A::helper`).
        let here = self.parsed(path, side).await;
        let bare = here.as_ref().is_some_and(|h| {
            let text = h
                .source
                .split('\n')
                .nth(line.saturating_sub(1) as usize)
                .unwrap_or("");
            text.match_indices(name).any(|(at, _)| {
                let before = &text[..at];
                !(before.ends_with('.') || before.ends_with("->") || before.ends_with("::"))
            })
        });
        if let Some(here) = here.filter(|_| bare) {
            let (source, lang, wanted) = (here.source.clone(), here.lang, name.to_owned());
            if let Ok(Some((at, col))) =
                blocking(move || nit_core::local_definition(&source, lang, line, &wanted)).await
            {
                let text = here
                    .source
                    .split('\n')
                    .nth(at.saturating_sub(1) as usize)
                    .unwrap_or("");
                return json!([info.location(path, at, col, text)]);
            }
        }
        if let Some(via) = self.through_imports(name, path, side, line).await {
            return json!([info.definition(&via.path, &via.sym, &via.file.source)]);
        }
        // A name imported under another one (`use a::b as c`) is looked for as the original.
        // In Zig the import is itself a constant (`const c = a.b;`): one the file declares as
        // anything else is its own.
        let original = self.parsed(path, side).await.and_then(|here| {
            if here
                .symbols
                .iter()
                .any(|s| s.name == name && s.kind != "constant")
            {
                return None;
            }
            here.aliases
                .iter()
                .find(|(local, _)| local == name)
                .map(|(_, original)| original.clone())
        });
        let name = original.as_deref().unwrap_or(name);
        let mut out: Vec<Location> = Vec::new();
        let add = |out: &mut Vec<Location>, file: &str, sym: &Symbol, text: &str| {
            if !out
                .iter()
                .any(|l| l.path == file && l.line == sym.name_line)
            {
                out.push(info.definition(file, sym, text));
            }
        };
        // The current file as the reader sees it (either side of the diff), then the rest of the repo.
        if let Some(here) = self.parsed(path, side).await {
            for sym in here.symbols.iter().filter(|s| s.name == name) {
                add(&mut out, path, sym, &here.source);
            }
        }
        self.ready.clone().await;
        let (finder, wanted, fallback) =
            (Arc::clone(&self.finder), name.to_owned(), out.is_empty());
        let found = blocking(move || finder.definitions(&wanted, fallback))
            .await
            .unwrap_or_default();
        let mut texts: HashMap<String, Option<String>> = HashMap::new();
        for d in found {
            if !texts.contains_key(&d.path) {
                let text = self.source(&d.path, Side::Additions).await;
                texts.insert(d.path.clone(), text);
            }
            if let Some(Some(text)) = texts.get(&d.path) {
                add(&mut out, &d.path, &d.symbol, text);
            }
        }
        let from: Vec<u16> = path.encode_utf16().collect();
        let shared = |a: &str| {
            a.encode_utf16()
                .zip(&from)
                .take_while(|(x, y)| x == *y)
                .count()
        };
        self.drop_re_exports(&mut out, name).await;
        // JavaScript's localeCompare, approximated as case-insensitive, then byte order.
        out.sort_by(|a, b| {
            (b.path == path)
                .cmp(&(a.path == path))
                .then(is_test(&a.path).cmp(&is_test(&b.path)))
                .then(b.in_diff.cmp(&a.in_diff))
                .then(shared(&b.path).cmp(&shared(&a.path)))
                .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                .then_with(|| a.path.cmp(&b.path))
        });
        json!(out)
    }

    /// Leaves out of `out` the constants that only pass another's declaration on under the same
    /// name (Zig's `pub const deep = a.deep;`): a re-export leads to the declaration, when that
    /// was found too.
    async fn drop_re_exports(&self, out: &mut Vec<Location>, name: &str) {
        if out.len() < 2 {
            return;
        }
        let mut passes_on = Vec::with_capacity(out.len());
        for l in out.iter() {
            let file = self.parsed(&l.path, Side::Additions).await;
            passes_on.push(file.is_some_and(|f| {
                f.aliases
                    .iter()
                    .any(|(local, original)| local == name && original == name)
            }));
        }
        if passes_on.contains(&false) {
            let mut keep = passes_on.into_iter().map(|p| !p);
            out.retain(|_| keep.next().unwrap_or(true));
        }
    }

    /// Uses of `name` in code (not comments or strings): `{ changed, untouched, text, truncated }`,
    /// split into lines this diff changed and lines it didn't. Matches in files nit has no
    /// grammar for can't be checked; they're reported apart, as `text`.
    pub async fn references(&self, name: &str, patch: &str) -> Value {
        let info = self.diff_info(patch);
        self.ready.clone().await;
        let (finder, wanted, in_diff) = (
            Arc::clone(&self.finder),
            name.to_owned(),
            info.names.clone(),
        );
        let mut found = blocking(move || finder.references(&wanted, &in_diff))
            .await
            .unwrap_or_default();
        // A line that has the name twice is listed once.
        found
            .items
            .dedup_by(|b, a| a.path == b.path && a.line == b.line);
        let (mut changed, mut untouched, mut text) = (Vec::new(), Vec::new(), Vec::new());
        for r in found.items {
            let loc = Location {
                kind: r.definition.then_some("definition"),
                ..info.location(&r.path, r.line, r.col, &r.text)
            };
            if r.written.is_none() {
                text.push(loc);
            } else if loc.changed {
                changed.push(loc);
            } else {
                untouched.push(loc);
            }
        }
        json!({"changed": changed, "untouched": untouched, "text": text, "truncated": found.truncated})
    }

    /// Where code has the shape of `pattern` (ast-grep's: `throw new Response($$$)`,
    /// `$X.status === 429`), in `lang` or every language it parses as:
    /// `{ results, truncated, langs, parsed }`, each place marked when this diff changed it.
    /// Only the files holding the pattern's longest literal word are parsed.
    ///
    /// # Errors
    /// When the pattern parses as no language tried, or `lang` isn't one nit reads.
    pub async fn shaped(
        &self,
        pattern: &str,
        lang: Option<&str>,
        scope: &[String],
        patch: &str,
    ) -> Result<Value, String> {
        let lang = match lang.filter(|l| !l.is_empty()) {
            Some(l) => Some(
                l.parse::<nit_core::DiffLang>()
                    .map_err(|_| format!("nit doesn't read {l:?}: say typescript, tsx, javascript, python, rust, go, java, ruby, …"))?,
            ),
            None => None,
        };
        let info = self.diff_info(patch);
        self.ready.clone().await;
        let (finder, pattern) = (Arc::clone(&self.finder), pattern.to_owned());
        // Only files the scope keeps are parsed: a path prefix or `*.ext`, `!` to leave out.
        let (out, within): (Vec<String>, Vec<String>) =
            scope.iter().cloned().partition(|r| r.starts_with('!'));
        let keeps = move |path: &str| {
            let fits = |rule: &str| match rule.strip_prefix("*.") {
                Some(ext) => path.ends_with(&format!(".{ext}")),
                None => path.starts_with(rule),
            };
            !out.iter().any(|r| fits(&r[1..]))
                && (within.is_empty() || within.iter().any(|r| fits(r)))
        };
        let found = blocking(move || finder.shaped(&pattern, lang, &keeps, MOST_SHAPED)).await?;
        let results: Vec<Location> = found
            .matches
            .iter()
            .map(|m| info.location(&m.path, m.line, m.col, &m.text))
            .collect();
        Ok(json!({
            "results": results,
            "truncated": found.truncated,
            "langs": found.langs,
            "parsed": found.parsed,
        }))
    }

    /// Repo-wide text search through fff's warm index, recently used files first. The query may
    /// start with fff's scopes (`*.ts`, `src/`). Lines are cut to 400 characters.
    pub async fn search(&self, query: &str, options: SearchOptions) -> Value {
        let none = json!({"matches": [], "truncated": false, "next": null});
        // The page cursor is where the last page stopped in the index.
        let offset = match options.after.as_deref().filter(|a| !a.is_empty()) {
            None => 0,
            Some(after) => match after.trim().parse::<u32>() {
                Ok(offset) => offset,
                Err(_) => return none,
            },
        };
        self.ready.clone().await;
        let grep = GrepOptions {
            regex: options.regex,
            smart_case: !options.case_sensitive,
            offset,
            page_size: 200,
            max_matches_per_file: 100,
            time_budget_ms: 1500,
            context: 2,
            classify_definitions: false,
        };
        let (finder, query) = (Arc::clone(&self.finder), query.to_owned());
        let Ok(page) = blocking(move || finder.grep(&query, grep)).await else {
            return none;
        };
        let matches: Vec<Value> = page
            .matches
            .iter()
            .map(|m| {
                let text = cut(&m.text, 400);
                let length = text.encode_utf16().count();
                let lines = |l: &[String]| l.iter().map(|l| cut(l, 400).to_owned()).collect::<Vec<_>>();
                json!({
                    "path": m.path,
                    "line": m.line,
                    "text": text,
                    "before": lines(&m.before),
                    "after": lines(&m.after),
                    "ranges": m.ranges.iter().filter(|(a, _)| (*a as usize) < length).map(|(a, b)| [a, b]).collect::<Vec<_>>(),
                })
            })
            .collect();
        let mut out = json!({
            "matches": matches,
            "truncated": page.next != 0,
            "next": (page.next != 0).then(|| page.next.to_string()),
        });
        if let Some(e) = page.regex_error.filter(|e| !e.is_empty()) {
            out["regexError"] = json!(e);
        }
        out
    }

    /// Matches as the agent reads them: by file, definitions marked, lines cut short, a note
    /// when there's more. Nothing from a file `hidden` names.
    async fn for_agent(
        &self,
        search: impl FnOnce(&Finder) -> Result<Page, EngineError> + Send + 'static,
        what: &str,
        hidden: Hidden,
        patterns: &[String],
    ) -> String {
        self.ready.clone().await;
        let finder = Arc::clone(&self.finder);
        let page = match blocking(move || search(&finder)).await {
            Ok(page) => page,
            Err(e) => return format!("Search failed: {e}"),
        };
        let matches: Vec<_> = page.matches.iter().filter(|m| !hidden(&m.path)).collect();
        if matches.is_empty() {
            return format!("No matches for {what}.");
        }
        let mut out = Vec::new();
        if let Some(e) = page.regex_error.as_deref().filter(|e| !e.is_empty()) {
            out.push(format!("Not a valid regex, searched as text: {e}"));
        }
        // Several patterns: which each line holds, and how many hits each had, none included.
        let held = |text: &str| -> Vec<&str> {
            let lower = text.to_lowercase();
            patterns
                .iter()
                .filter(|p| lower.contains(&p.to_lowercase()))
                .map(String::as_str)
                .collect()
        };
        if !patterns.is_empty() {
            let tally: Vec<String> = patterns
                .iter()
                .map(|p| {
                    let lines: Vec<&&nit_core::Match> = matches
                        .iter()
                        .filter(|m| held(&m.text).contains(&p.as_str()))
                        .collect();
                    let files: HashSet<&str> = lines.iter().map(|m| m.path.as_str()).collect();
                    let quoted = serde_json::to_string(p).unwrap_or_default();
                    match (lines.len(), files.len()) {
                        (0, _) => format!("{quoted}: none"),
                        (l, f) => format!(
                            "{quoted}: {l} line{} in {f} file{}",
                            if l == 1 { "" } else { "s" },
                            if f == 1 { "" } else { "s" }
                        ),
                    }
                })
                .collect();
            out.push(tally.join("; "));
        }
        // path:line on every hit: the next call's `at`.
        for m in matches {
            let def = if m.definition { " [def]" } else { "" };
            let tags = held(&m.text);
            let tags = if patterns.is_empty() || tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            out.push(format!(
                "{}:{}{tags}{def}: {}",
                m.path,
                m.line,
                cut(m.text.trim(), 200)
            ));
        }
        if page.next != 0 {
            out.push("(more matches: narrow with scope, \"src/\" or \"*.ts\")".into());
        }
        out.join("\n")
    }

    /// The agent's `grep` tool: plain text for the model. Constraints (`*.ts`, `src/`, `!test/`,
    /// a file's path) go before the text.
    pub async fn grep_for_agent(&self, query: &str, regex: bool, hidden: Hidden) -> String {
        let what = serde_json::to_string(query).unwrap_or_default();
        let query = query.to_owned();
        self.for_agent(
            move |f| {
                f.agent_grep(
                    &query,
                    GrepOptions {
                        regex,
                        ..AGENT_GREP
                    },
                )
            },
            &what,
            hidden,
            &[],
        )
        .await
    }

    /// The agent's `multi_grep`: any of several literal patterns (name variants), in one pass.
    pub async fn multi_grep_for_agent(
        &self,
        patterns: &[String],
        constraints: Option<&str>,
        hidden: Hidden,
    ) -> String {
        let what = patterns.join(" | ");
        let patterns_owned = patterns.to_vec();
        let (patterns, constraints) = (patterns.to_vec(), constraints.map(str::to_owned));
        self.for_agent(
            move |f| {
                let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
                f.multi_grep(&patterns, constraints.as_deref(), AGENT_GREP)
            },
            &what,
            hidden,
            &patterns_owned,
        )
        .await
    }

    /// The agent's `find_files`: fuzzy file names, recently used and changed files first.
    pub async fn find_for_agent(&self, query: &str, hidden: Hidden) -> String {
        self.ready.clone().await;
        let (finder, wanted) = (Arc::clone(&self.finder), query.to_owned());
        let found = blocking(move || finder.files(&wanted, 30)).await;
        match found.map(|files| {
            files
                .into_iter()
                .filter(|f| !hidden(&f.path))
                .collect::<Vec<_>>()
        }) {
            Ok(files) if files.is_empty() => format!(
                "No files match {}.",
                serde_json::to_string(query).unwrap_or_default()
            ),
            Ok(files) => files
                .iter()
                .map(|f| {
                    if f.git_status == "clean" {
                        f.path.clone()
                    } else {
                        format!("{} ({})", f.path, f.git_status)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Err(e) => format!("Search failed: {e}"),
        }
    }
}

mod change;
mod impact;
mod old_form;
mod old_side;
mod restated;

#[cfg(test)]
mod conformance;
#[cfg(test)]
mod tests;

/// nit's own engine as a [`CodeIntel`] provider: always there, by name and syntax rather than by
/// type, and the fallback whenever a language server cannot answer.
#[async_trait::async_trait]
impl nit_lsp::code_intel::CodeIntel for Navigator {
    fn source(&self) -> nit_lsp::code_intel::Source {
        nit_lsp::code_intel::Source::TreeSitter
    }

    async fn probe(&self) -> nit_lsp::code_intel::IntelProbe {
        nit_lsp::code_intel::IntelProbe {
            installed: true,
            version: None,
            note: None,
        }
    }

    async fn definition(
        &self,
        path: &str,
        line: u32,
        col: u32,
    ) -> nit_lsp::code_intel::Answer<Vec<nit_lsp::code_intel::Place>> {
        let Some(name) = self.identifier_at(path, Side::Additions, line, col).await else {
            return nit_lsp::code_intel::Answer::Found(Vec::new());
        };
        nit_lsp::code_intel::Answer::Found(places_of(
            &Navigator::definition(self, &name, path, Side::Additions, line, "").await,
        ))
    }

    async fn references(
        &self,
        path: &str,
        line: u32,
        col: u32,
    ) -> nit_lsp::code_intel::Answer<Vec<nit_lsp::code_intel::Place>> {
        let Some(name) = self.identifier_at(path, Side::Additions, line, col).await else {
            return nit_lsp::code_intel::Answer::Found(Vec::new());
        };
        let found = Navigator::references(self, &name, "").await;
        let mut places = places_of(&found["changed"]);
        places.extend(places_of(&found["untouched"]));
        nit_lsp::code_intel::Answer::Found(places)
    }

    async fn document_symbols(
        &self,
        path: &str,
    ) -> nit_lsp::code_intel::Answer<Vec<nit_lsp::code_intel::OutlineSymbol>> {
        let Some(file) = self.parsed(path, Side::Additions).await else {
            return nit_lsp::code_intel::Answer::Found(Vec::new());
        };
        let outline = file.outline.as_ref().unwrap_or(&file.symbols);
        nit_lsp::code_intel::Answer::Found(
            outline
                .iter()
                .map(|s| nit_lsp::code_intel::OutlineSymbol {
                    name: s.name.clone(),
                    kind: s.kind.into(),
                    line: s.line,
                    end_line: s.end_line,
                    name_line: s.name_line,
                    name_col: s.name_col,
                })
                .collect(),
        )
    }
}

/// The places in a list of the page's locations.
fn places_of(locations: &Value) -> Vec<nit_lsp::code_intel::Place> {
    locations
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some(nit_lsp::code_intel::Place {
                path: l["path"].as_str()?.to_owned(),
                line: u32::try_from(l["line"].as_u64()?).ok()?,
                col: u32::try_from(l["col"].as_u64()?).ok()?,
                outside: None,
            })
        })
        .collect()
}
