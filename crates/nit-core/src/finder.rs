//! Repo-wide search: fff's warm file index and grep, plus the work that needs both the index
//! and a parser (references, definitions, structural search), done in parallel.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use crate::cols::{to_u32, utf16_at};
use crate::{facts, EngineError, Lang, Symbol, Written};
use aho_corasick::AhoCorasick;
use fff_search::{
    ContentCacheBudget, DefinitionMode, FilePicker, FilePickerOptions, FuzzySearchOptions,
    GrepMode, GrepResult, GrepSearchOptions, PaginationArgs, QueryParser, SharedFilePicker,
    SharedFrecency,
};
use rayon::prelude::*;
use regex::Regex;

/// Files parsed for one question, at most.
const MAX_FILES_CHECKED: usize = 150;
/// The most lines one whole-word search returns.
const WORD_PAGE: usize = 1000;
/// The most lines one whole-word search returns from a file.
const WORD_PER_FILE: usize = 200;
/// The most lines one pass for several names reads into memory.
const WORDS_PAGE: usize = 20_000;
/// How long one search for whole words goes on once it has found some.
const WORD_BUDGET_MS: u64 = 2000;
/// The bytes of a matched line fff keeps, at most; it cuts the rest at a character boundary.
const FFF_LINE_BYTES: usize = 512;
/// Files whose content fff keeps mmapped for one review: fff's own budget (512 MB for a repo of
/// this size) is sized for one long-lived editor, not one index per open review.
const FFF_CACHE_FILES: usize = 2_000;
/// Bytes of file content fff keeps mmapped for one review.
const FFF_CACHE_BYTES: u64 = 8 * 1024 * 1024;

/// One page of a grep.
#[derive(Debug, Clone, Copy)]
pub struct GrepOptions {
    pub regex: bool,
    /// Case-insensitive unless the pattern has an uppercase letter.
    pub smart_case: bool,
    /// Where the previous page ended ([`Page::next`]); 0 for the first.
    pub offset: u32,
    pub page_size: u32,
    pub max_matches_per_file: u32,
    /// 0 for no limit.
    pub time_budget_ms: u32,
    /// Lines of context on each side.
    pub context: u32,
    pub classify_definitions: bool,
}

/// A matched line. Offsets are UTF-16 units within `text`.
#[derive(Debug, Clone)]
pub struct Match {
    pub path: String,
    /// 1-based.
    pub line: u32,
    pub text: String,
    pub ranges: Vec<(u32, u32)>,
    pub definition: bool,
    pub before: Vec<String>,
    pub after: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Page {
    pub matches: Vec<Match>,
    /// The offset of the next page; 0 when this is the last.
    pub next: u32,
    /// Set when a regex didn't compile and the text was searched for literally.
    pub regex_error: Option<String>,
}

#[derive(Debug)]
pub struct FileHit {
    pub path: String,
    /// "clean", "modified", "untracked"…
    pub git_status: &'static str,
}

/// A use of a name: one for each time a line has it.
#[derive(Debug)]
pub struct Reference {
    pub path: String,
    pub line: u32,
    /// UTF-16 units.
    pub col: u32,
    pub text: String,
    pub definition: bool,
    /// How the name is written here; `None` where nit has no grammar for the file, so the
    /// match is text that may sit in a comment or string.
    pub written: Option<Written>,
    /// A call follows the name.
    pub called: bool,
    /// The file declares the name itself, outside any other declaration and not as a member.
    pub declared_here: bool,
}

#[derive(Debug, Default)]
pub struct References {
    pub items: Vec<Reference>,
    /// More files matched than were checked.
    pub truncated: bool,
}

/// Where a name is declared.
#[derive(Debug)]
pub struct Definition {
    pub path: String,
    pub symbol: Symbol,
}

/// A raw match with byte offsets, before it is shaped for a caller.
#[derive(Clone)]
struct Hit {
    path: String,
    line: u32,
    /// Byte column of the first match.
    col: usize,
    text: String,
    /// The whole line, where fff cut `text` short.
    full: Option<String>,
    ranges: Vec<(u32, u32)>,
    definition: bool,
    before: Vec<String>,
    after: Vec<String>,
}

impl Hit {
    /// The matched line as it is in the file.
    fn line_text(&self) -> &str {
        self.full.as_deref().unwrap_or(&self.text)
    }

    /// Whether fff may have cut the line: a cut floors to a character boundary, at most three
    /// bytes back.
    fn cut(&self) -> bool {
        self.text.len() + 3 >= FFF_LINE_BYTES
    }
}

fn hits(result: &GrepResult<'_>, picker: &FilePicker) -> Vec<Hit> {
    result
        .matches
        .iter()
        .filter_map(|m| {
            let file = result.files.get(m.file_index)?;
            (!file.is_binary()).then(|| Hit {
                path: file.relative_path(picker),
                line: u32::try_from(m.line_number).unwrap_or(u32::MAX),
                col: m.match_byte_offsets.first().map_or(m.col, |r| r.0 as usize),
                text: m.line_content.clone(),
                full: None,
                ranges: m.match_byte_offsets.to_vec(),
                definition: m.is_definition,
                before: m.context_before.clone(),
                after: m.context_after.clone(),
            })
        })
        .collect()
}

/// The date a file name starts with, as fourteen digits: a migration's `20261003222137_…`, a
/// note's `2026-11-06-…`. `None` for names that don't start with one.
#[must_use]
pub fn stamp(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let digits: String = name
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '_' | 'T'))
        .filter(char::is_ascii_digit)
        .take(14)
        .collect();
    (digits.len() >= 8 && (digits.starts_with("19") || digits.starts_with("20")))
        .then(|| format!("{digits:0<14}"))
}

/// Files named by date read newest first: among a folder's dated files on this page the latest
/// comes first, since the latest migration is the one in force. Other files keep their places.
/// Per page, so a folder split across two pages is ordered within each.
fn newest_first(files: &mut [(String, Vec<Hit>)]) {
    let mut dated: HashMap<&str, Vec<(usize, String)>> = HashMap::new();
    for (i, (path, _)) in files.iter().enumerate() {
        if let Some(stamp) = stamp(path) {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            dated.entry(folder).or_default().push((i, stamp));
        }
    }
    let mut order: Vec<usize> = (0..files.len()).collect();
    for slots in dated.values() {
        let mut latest = slots.clone();
        latest.sort_by(|a, b| b.1.cmp(&a.1));
        for ((slot, _), (file, _)) in slots.iter().zip(latest) {
            if let Some(o) = order.get_mut(*slot) {
                *o = file;
            }
        }
    }
    let mut taken: Vec<Option<(String, Vec<Hit>)>> =
        files.iter_mut().map(|f| Some(std::mem::take(f))).collect();
    for (slot, from) in order.into_iter().enumerate() {
        if let (Some(to), Some(file)) = (
            files.get_mut(slot),
            taken.get_mut(from).and_then(Option::take),
        ) {
            *to = file;
        }
    }
}

fn page(result: &GrepResult<'_>, picker: &FilePicker) -> Page {
    let mut files = by_file(hits(result, picker));
    newest_first(&mut files);
    Page {
        matches: files
            .into_iter()
            .flat_map(|(_, hits)| hits)
            .map(|h| Match {
                ranges: h
                    .ranges
                    .iter()
                    .map(|&(a, b)| (utf16_at(&h.text, a as usize), utf16_at(&h.text, b as usize)))
                    .collect(),
                path: h.path,
                line: h.line,
                text: h.text,
                definition: h.definition,
                before: h.before,
                after: h.after,
            })
            .collect(),
        next: to_u32(result.next_file_offset),
        regex_error: result.regex_fallback_error.clone(),
    }
}

fn search_options(o: GrepOptions) -> GrepSearchOptions {
    GrepSearchOptions {
        max_matches_per_file: o.max_matches_per_file as usize,
        smart_case: o.smart_case,
        file_offset: o.offset as usize,
        page_limit: o.page_size as usize,
        mode: if o.regex {
            GrepMode::Regex
        } else {
            GrepMode::PlainText
        },
        time_budget_ms: u64::from(o.time_budget_ms),
        before_context: o.context as usize,
        after_context: o.context as usize,
        classify_definitions: if o.classify_definitions {
            DefinitionMode::Classify
        } else {
            DefinitionMode::Off
        },
        ..GrepSearchOptions::default()
    }
}

/// Parsing is CPU-bound and memory-hungry per thread, so the pool is capped: a small machine
/// isn't swamped and a big one gains little past eight.
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("nit-parse-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

/// `f` over `items` on the parsing pool, results in the items' order.
pub(crate) fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    match pool() {
        Some(pool) => pool.install(|| items.par_iter().map(&f).collect()),
        None => items.iter().map(f).collect(),
    }
}

/// A word boundary for each end of `name`, where it has one: `\b` needs a word character on
/// its side, so `$store`, `valid?` or `café` would match nothing. ASCII only, as fff's regex is;
/// the caller checks the whole word after.
fn edges(name: &str) -> (&'static str, &'static str) {
    let edge = |c: Option<char>| {
        if c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            r"\b"
        } else {
            ""
        }
    };
    (edge(name.chars().next()), edge(name.chars().next_back()))
}

/// Documentation: a mention there isn't a use.
fn is_docs(path: &str) -> bool {
    static DOCS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)\.(md|mdx|markdown|txt|rst|adoc)$").ok());
    DOCS.as_ref().is_some_and(|docs| docs.is_match(path))
}

fn pattern(source: &str) -> Result<Regex, EngineError> {
    Regex::new(source).map_err(|e| EngineError::Pattern(e.to_string()))
}

/// Hits grouped by file, files in the order they first matched.
fn by_file(hits: Vec<Hit>) -> Lines {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut files: Vec<(String, Vec<Hit>)> = Vec::new();
    for hit in hits {
        let i = *at.entry(hit.path.clone()).or_insert_with(|| {
            files.push((hit.path.clone(), Vec::new()));
            files.len() - 1
        });
        if let Some((_, list)) = files.get_mut(i) {
            list.push(hit);
        }
    }
    files
}

/// Lines by file, in the order the search came to them.
type Lines = Vec<(String, Vec<Hit>)>;

/// The lines that hold each of several names, found together ([`Finder::words`]).
#[derive(Default)]
pub struct Words(HashMap<String, Lines>);

/// `text` as a pattern with nothing in it fff reads as its own: a space would end the pattern,
/// and a word with a slash or a star would narrow the files.
fn literal(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' {
            let _ = write!(out, "\\x{:02X}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `name`, found at `at`, ends where a word ends: `\b` on each side that is a word's
/// letter, as [`edges`] asks fff for it.
fn on_edges(line: &str, name: &str, at: usize) -> bool {
    let letter = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
    let (line, word) = (line.as_bytes(), name.as_bytes());
    let end = at + word.len();
    !(word.first().is_some_and(letter) && at > 0 && line.get(at - 1).is_some_and(letter)
        || word.last().is_some_and(letter) && line.get(end).is_some_and(letter))
}

/// The lines of one file with each of `names`, by its place among them. `any` finds the names.
fn split(any: &AhoCorasick, names: &[&str], hits: &[Hit]) -> Vec<Vec<Hit>> {
    let mut of = vec![Vec::new(); names.len()];
    let mut on_line = HashSet::new();
    for hit in hits {
        on_line.clear();
        for found in any.find_overlapping_iter(hit.line_text()) {
            let i = found.pattern().as_usize();
            if let (Some(name), Some(lines)) = (names.get(i), of.get_mut(i)) {
                if lines.len() < WORD_PER_FILE
                    && on_edges(hit.line_text(), name, found.start())
                    && on_line.insert(i)
                {
                    lines.push(hit.clone());
                }
            }
        }
    }
    of
}

/// The index of one repository. Scanning and watching run on fff's background threads.
pub struct Finder {
    picker: SharedFilePicker,
    root: PathBuf,
}

impl Finder {
    /// The index of `root`, not started: until [`Self::start`] a search fails with
    /// [`EngineError::Closed`].
    #[must_use]
    pub fn new(root: &str) -> Self {
        Self {
            picker: SharedFilePicker::default(),
            root: PathBuf::from(root),
        }
    }

    /// Starts indexing in the background, on every core. Called once.
    ///
    /// # Errors
    /// When the directory can't be indexed.
    pub fn start(&self) -> Result<(), EngineError> {
        FilePicker::new_with_shared_state(
            self.picker.clone(),
            SharedFrecency::default(),
            FilePickerOptions {
                base_path: self.root.to_string_lossy().into_owned(),
                enable_mmap_cache: false,
                // The bigram content index costs ~100 MB on a large repository and fff builds it
                // eagerly, before any grep happens. Off, the review holds only the file list; grep
                // still works, scanning files directly within its time budget and mmap cache. Do not
                // turn this on without making fff build it lazily on the first grep.
                enable_content_indexing: false,
                cache_budget: Some(ContentCacheBudget {
                    max_files: FFF_CACHE_FILES,
                    max_bytes: FFF_CACHE_BYTES,
                    ..ContentCacheBudget::default()
                }),
                ..FilePickerOptions::default()
            },
        )?;
        Ok(())
    }

    /// Starts indexing `root` in the background.
    ///
    /// # Errors
    /// When the directory can't be indexed.
    pub fn open(root: &str) -> Result<Self, EngineError> {
        let finder = Self::new(root);
        finder.start()?;
        Ok(finder)
    }

    /// Waits until the files are listed; false if the scan is still going after `timeout`.
    /// A search before then can miss files.
    #[must_use]
    pub fn wait_until_ready(&self, timeout: Duration) -> bool {
        self.picker.wait_for_indexing_complete(timeout)
    }

    /// Stops the watcher and frees the index. Later calls fail with [`EngineError::Closed`].
    pub fn close(&self) {
        self.picker.shutdown_watches_and_wait();
        if let Ok(mut guard) = self.picker.write() {
            drop(guard.take());
        }
    }

    fn with<R>(
        &self,
        f: impl FnOnce(&FilePicker) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let guard = self.picker.read()?;
        f(guard.as_ref().ok_or(EngineError::Closed)?)
    }

    /// Text search. The query may start with fff's scopes (`*.ts`, `src/`, `!test/`).
    ///
    /// # Errors
    /// When the index is closed.
    pub fn grep(&self, query: &str, options: GrepOptions) -> Result<Page, EngineError> {
        self.with(|picker| {
            let parsed = fff_search::parse_grep_query(query);
            Ok(page(
                &picker.grep(&parsed, &search_options(options)),
                picker,
            ))
        })
    }

    /// [`Self::grep`] for an agent: a file's name or path before the text is a scope too
    /// (`src/occt.cc mesh`, `schema.rs TODO`), as are `*quote*` globs.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn agent_grep(&self, query: &str, options: GrepOptions) -> Result<Page, EngineError> {
        self.with(|picker| {
            let parsed = QueryParser::new(fff_search::AiGrepConfig).parse(query);
            Ok(page(
                &picker.grep(&parsed, &search_options(options)),
                picker,
            ))
        })
    }

    /// Lines matching any of several literal patterns, in one pass.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn multi_grep(
        &self,
        patterns: &[&str],
        constraints: Option<&str>,
        options: GrepOptions,
    ) -> Result<Page, EngineError> {
        self.with(|picker| {
            let constraints = constraints.map_or_default(|c| {
                QueryParser::new(fff_search::AiGrepConfig).parse_constraints(c)
            });
            Ok(page(
                &picker.multi_grep(patterns, &constraints, &search_options(options)),
                picker,
            ))
        })
    }

    /// Fuzzy file-name search, recently used and changed files first.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn files(&self, query: &str, limit: usize) -> Result<Vec<FileHit>, EngineError> {
        self.with(|picker| {
            let parser = QueryParser::default();
            let parsed = parser.parse(query);
            let found = picker.fuzzy_search(
                &parsed,
                None,
                FuzzySearchOptions {
                    max_threads: 0,
                    current_file: None,
                    project_path: Some(picker.base_path()),
                    combo_boost_score_multiplier: 100,
                    min_combo_count: 3,
                    pagination: PaginationArgs { offset: 0, limit },
                },
            );
            Ok(found
                .items
                .iter()
                .map(|file| FileHit {
                    path: file.relative_path(picker),
                    git_status: fff_search::git::format_git_status(file.git_status),
                })
                .collect())
        })
    }

    /// Paths of every indexed file `keep` accepts.
    pub(crate) fn paths(&self, keep: impl Fn(&str) -> bool) -> Result<Vec<String>, EngineError> {
        self.with(|picker| {
            Ok(picker
                .get_files()
                .iter()
                .map(|file| file.relative_path(picker))
                .filter(|path| keep(path))
                .collect())
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The files with `name` as a whole word, in index order, and whether that is all of them:
    /// a word on more lines than one search returns may be in files it didn't reach.
    pub(crate) fn files_with_word(&self, name: &str) -> Result<(Vec<String>, bool), EngineError> {
        let files = self.word(name)?;
        let hits: usize = files.iter().map(|(_, hits)| hits.len()).sum();
        let all = hits < WORD_PAGE;
        Ok((files.into_iter().map(|(path, _)| path).collect(), all))
    }

    /// Lines holding `name` as a whole word, exact case, by file.
    fn word(&self, name: &str) -> Result<Lines, EngineError> {
        let found = self.with(|picker| {
            let (start, end) = edges(name);
            let query = format!("{start}{}{end}", regex::escape(name));
            let parsed = fff_search::parse_grep_query(&query);
            let options = GrepSearchOptions {
                max_matches_per_file: WORD_PER_FILE,
                smart_case: false,
                page_limit: WORD_PAGE,
                mode: GrepMode::Regex,
                time_budget_ms: WORD_BUDGET_MS,
                classify_definitions: DefinitionMode::Classify,
                ..GrepSearchOptions::default()
            };
            Ok(hits(&picker.grep(&parsed, &options), picker))
        })?;
        let mut files = by_file(found);
        self.complete(&mut files);
        Ok(whole(name, files))
    }

    /// Reads the lines fff cut short.
    fn complete(&self, files: &mut Lines) {
        for (path, hits) in files {
            if !hits.iter().any(Hit::cut) {
                continue;
            }
            let source = facts::read_text(&self.root, path).unwrap_or_default();
            let lines: Vec<&str> = source.split('\n').collect();
            for hit in hits.iter_mut().filter(|h| h.cut()) {
                let line = lines.get(hit.line.saturating_sub(1) as usize);
                hit.full = line.map(|l| l.trim_end_matches('\r').to_owned());
            }
        }
    }

    /// Looks for all of `names` in one pass over the files, where asking for each opens the same
    /// files again and again. What it finds of a name is what a search for it alone does; a name
    /// it leaves out is searched for alone when it is asked about.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn words<'n>(
        &self,
        names: impl IntoIterator<Item = &'n str>,
    ) -> Result<Words, EngineError> {
        let mut words = Words::default();
        let mut left: Vec<&str> = names.into_iter().filter(|n| !n.is_empty()).collect();
        left.sort_unstable();
        left.dedup();
        while left.len() > 1 {
            // As one pattern, not fff's search for several texts: that one passes over files
            // when its index can't narrow one of them.
            let query = format!(
                "({})",
                left.iter()
                    .map(|n| literal(n))
                    .collect::<Vec<_>>()
                    .join("|")
            );
            let (found, all) = self.with(|picker| {
                let options = GrepSearchOptions {
                    max_matches_per_file: usize::MAX,
                    smart_case: false,
                    page_limit: WORDS_PAGE,
                    mode: GrepMode::Regex,
                    time_budget_ms: WORD_BUDGET_MS,
                    classify_definitions: DefinitionMode::Classify,
                    ..GrepSearchOptions::default()
                };
                let result = picker.grep(&fff_search::parse_grep_query(&query), &options);
                Ok((hits(&result, picker), result.next_file_offset == 0))
            })?;
            let mut files = by_file(found);
            self.complete(&mut files);
            let Ok(any) = AhoCorasick::new(&left) else {
                break;
            };
            let mut by_name: Vec<(usize, Lines)> = vec![(0, Vec::new()); left.len()];
            let split = parallel(&files, |(_, hits)| split(&any, &left, hits));
            for ((path, _), of) in files.iter().zip(split) {
                for ((count, lines), hits) in by_name.iter_mut().zip(of) {
                    if *count < WORD_PAGE && !hits.is_empty() {
                        *count += hits.len();
                        lines.push((path.clone(), hits));
                    }
                }
            }
            // The page ended before the files did: the names with a full answer are done, and
            // the rest, without those common ones, are looked for again from the start.
            let asked = left.len();
            let mut next = Vec::new();
            for (name, (count, lines)) in left.into_iter().zip(by_name) {
                if all || count >= WORD_PAGE {
                    words.0.insert(name.to_owned(), whole(name, lines));
                } else {
                    next.push(name);
                }
            }
            if next.len() == asked {
                break;
            }
            left = next;
        }
        Ok(words)
    }

    /// The lines with `name`: those `words` has, or a search for it.
    fn word_among(&self, words: &Words, name: &str) -> Result<Lines, EngineError> {
        words
            .0
            .get(name)
            .map_or_else(|| self.word(name), |lines| Ok(lines.clone()))
    }

    /// Uses of `name` in code: matches that are identifiers, not text in comments or strings.
    /// Files in `in_diff` are checked first.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn references(&self, name: &str, in_diff: &[String]) -> Result<References, EngineError> {
        self.references_among(&Words::default(), name, in_diff)
    }

    /// [`Self::references`], of a name looked for with others.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn references_among(
        &self,
        words: &Words,
        name: &str,
        in_diff: &[String],
    ) -> Result<References, EngineError> {
        let in_diff: HashSet<&str> = in_diff.iter().map(String::as_str).collect();
        // A mention in documentation isn't a use.
        let mut files: Vec<_> = self
            .word_among(words, name)?
            .into_iter()
            .filter(|(path, _)| !is_docs(path))
            .collect();
        files.sort_by_key(|(path, _)| !in_diff.contains(path.as_str()));
        let truncated = files.len() > MAX_FILES_CHECKED;
        files.truncate(MAX_FILES_CHECKED);
        let items = parallel(&files, |(path, hits)| {
            references_in(&self.root, path, hits, name)
        });
        Ok(References {
            items: items.into_iter().flatten().collect(),
            truncated,
        })
    }

    /// Every line that holds `name` as a whole word, outside documentation, as text: nothing
    /// is checked to be code (`written` is `None`). For names a grammar can't see, such as a
    /// SQL function called from a PL/pgSQL body or named in a string.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn mentions(&self, name: &str) -> Result<References, EngineError> {
        self.mentions_among(&Words::default(), name)
    }

    /// [`Self::mentions`], of a name looked for with others.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn mentions_among(&self, words: &Words, name: &str) -> Result<References, EngineError> {
        let files = self.word_among(words, name)?;
        let items = files
            .into_iter()
            .filter(|(path, _)| !is_docs(path))
            .flat_map(|(path, hits)| {
                hits.into_iter().map(move |hit| Reference {
                    path: path.clone(),
                    line: hit.line,
                    col: utf16_at(hit.line_text(), hit.col),
                    text: hit.line_text().trim().to_owned(),
                    definition: false,
                    written: None,
                    called: false,
                    declared_here: false,
                })
            })
            .collect();
        Ok(References {
            items,
            truncated: false,
        })
    }

    /// Where `name` is declared: in files whose matching lines look like declarations, or, when
    /// those have none and `fallback` is set, in every file that mentions it.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn definitions(&self, name: &str, fallback: bool) -> Result<Vec<Definition>, EngineError> {
        let declares = declares(name)?;
        let files = self.word(name)?;
        let check = |paths: Vec<&str>| -> Vec<Definition> {
            let paths: Vec<&str> = paths.into_iter().take(MAX_FILES_CHECKED).collect();
            parallel(&paths, |path| definitions_in(&self.root, path, name))
                .into_iter()
                .flatten()
                .collect()
        };
        // fff's guess and the pattern only pick which files to parse; the grammar decides.
        let likely = files
            .iter()
            .filter(|(_, hits)| {
                hits.iter()
                    .any(|h| h.definition || declares.is_match(h.line_text()))
            })
            .map(|(path, _)| path.as_str())
            .collect();
        let found = check(likely);
        if found.is_empty() && fallback {
            return Ok(check(files.iter().map(|(path, _)| path.as_str()).collect()));
        }
        Ok(found)
    }
}

impl Finder {
    /// The files with a line that reads as a declaration of `name`, by its text alone: nothing
    /// is parsed. For SQL, where `CREATE … FUNCTION name` is the declaration, that is enough to
    /// tell a migration that restates a function another file declared.
    ///
    /// # Errors
    /// When the index is closed.
    pub fn declared_by_text(&self, name: &str) -> Result<Vec<String>, EngineError> {
        let declares = declares(name)?;
        Ok(self
            .word(name)?
            .into_iter()
            .filter(|(_, hits)| hits.iter().any(|h| declares.is_match(h.line_text())))
            .map(|(path, _)| path)
            .collect())
    }
}

/// Whether a character is part of a word, in any alphabet.
fn in_word(c: char) -> bool {
    static LETTER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").ok());
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_' || c == '$';
    }
    let mut text = [0; 4];
    LETTER
        .as_ref()
        .is_some_and(|r| r.is_match(c.encode_utf8(&mut text)))
}

/// Where `name` first stands in `line` as a whole word, in bytes.
fn whole_word(line: &str, name: &str) -> Option<usize> {
    line.match_indices(name).map(|(at, _)| at).find(|&at| {
        let before = line.get(..at).and_then(|t| t.chars().next_back());
        let after = line.get(at + name.len()..).and_then(|t| t.chars().next());
        !(before.is_some_and(in_word) || after.is_some_and(in_word))
    })
}

/// The lines of `files` where `name` is a whole word, each with where it stands.
fn whole(name: &str, mut files: Lines) -> Lines {
    for (_, hits) in &mut files {
        hits.retain_mut(|hit| {
            whole_word(hit.line_text(), name).is_some_and(|at| {
                hit.col = at;
                true
            })
        });
    }
    files.retain(|(_, hits)| !hits.is_empty());
    files
}

/// A line that reads as a declaration of `name`, in any of the languages nit reads.
fn declares(name: &str) -> Result<Regex, EngineError> {
    let escaped = regex::escape(name);
    let (start, end) = edges(name);
    pattern(&format!(
        r#"(\b(function\*?|class|interface|type|enum|const|let|var|def|fn|func|struct|trait|module|namespace|impl|(?i:function|procedure|view|table|trigger))\s+([\w"]+\.)?"?{escaped}{end})|({start}{escaped}\s*[:=]\s*(async\b|\(|function\b|<))|(^\s*(async\s+|static\s+|public\s+|private\s+|protected\s+|get\s+|set\s+)*\*?{escaped}\s*[(<])"#
    ))
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.close();
    }
}

fn references_in(root: &Path, path: &str, hits: &[Hit], name: &str) -> Vec<Reference> {
    let reference = |hit: &Hit, col: usize, written: Option<(Written, bool)>| Reference {
        path: path.to_owned(),
        line: hit.line,
        col: utf16_at(hit.line_text(), col),
        text: hit.text.trim().to_owned(),
        definition: false,
        written: written.map(|(written, _)| written),
        called: written.is_some_and(|(_, called)| called),
        declared_here: false,
    };
    let Some(facts) = Lang::from_path(path).and_then(|lang| facts::of(root, path, lang)) else {
        return hits
            .iter()
            .map(|hit| reference(hit, hit.col, None))
            .collect();
    };
    let named = || facts.definitions.iter().filter(|s| s.name == name);
    let declared: HashSet<u32> = named().map(|s| s.name_line).collect();
    let declared_here = named().any(|s| !is_member(s.kind)) && {
        let all = &facts.definitions;
        let nested = crate::symbols::nested(all);
        (all.iter().zip(nested)).any(|(s, held)| s.name == name && !is_member(s.kind) && !held)
    };
    let mut found = Vec::new();
    for hit in hits {
        let row = hit.line.saturating_sub(1);
        // The match is the name's text; it is a use when an identifier is exactly that text.
        for (col, _) in hit.line_text().match_indices(name) {
            if let Some(written) = facts.identifier(row, to_u32(col), name.len()) {
                found.push(Reference {
                    definition: declared.contains(&hit.line),
                    declared_here,
                    ..reference(hit, col, Some(written))
                });
            }
        }
    }
    found
}

/// Whether a declaration of this kind belongs to a type: named through a value or the type,
/// never on its own from another file.
#[must_use]
pub fn is_member(kind: &str) -> bool {
    matches!(kind, "method" | "field")
}

fn definitions_in(root: &Path, path: &str, name: &str) -> Vec<Definition> {
    let Some(facts) = Lang::from_path(path).and_then(|lang| facts::of(root, path, lang)) else {
        return Vec::new();
    };
    facts
        .definitions
        .iter()
        .filter(|s| s.name == name)
        .map(|symbol| Definition {
            path: path.to_owned(),
            symbol: symbol.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{newest_first, stamp};

    #[test]
    fn names_that_start_with_a_date_have_a_stamp() {
        assert_eq!(
            stamp("db/migrations/20261003222137_app-shell.sql").as_deref(),
            Some("20261003222137")
        );
        assert_eq!(
            stamp(".ai/plans/2026-11-06-hide.md").as_deref(),
            Some("20261106000000")
        );
        assert_eq!(stamp("src/types.ts"), None);
        assert_eq!(stamp("src/1234567890.ts"), None);
    }

    #[test]
    fn dated_files_in_a_folder_come_newest_first_and_others_stay_put() {
        let mut files: Vec<_> = [
            "src/types.ts",
            "m/20260101_a.sql",
            "m/20260301_c.sql",
            "docs/x.md",
            "m/20260201_b.sql",
            "n/2025-01-01-old.md",
        ]
        .into_iter()
        .map(|p| (p.to_owned(), Vec::new()))
        .collect();
        newest_first(&mut files);
        let order: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            order,
            [
                "src/types.ts",
                "m/20260301_c.sql",
                "m/20260201_b.sql",
                "docs/x.md",
                "m/20260101_a.sql",
                "n/2025-01-01-old.md"
            ]
        );
    }
}
