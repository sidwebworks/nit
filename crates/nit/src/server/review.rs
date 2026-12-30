//! The review itself: its patch with what the reader hides left out, and which files were
//! viewed. A file's two sides are read in `sides.rs`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::json;
use sha1::{Digest, Sha1};

use super::api::{fail, internal, ok, ApiError, ApiResult};
use super::marks;
use super::ops::{PathInput, Steps};
use super::shape;
use super::state::{AppState, Shared};
use nit_ai::jobs::guide::place_guide;
use nit_app::conf::file::ConfigFile;
use nit_app::conf::settings::Files;
use nit_app::progress::{unsaid, Say, Step};
use nit_app::sync::lock;
use nit_app::text::plural;
use nit_app::types::{FileCategory, GuideChapter, LiveEvent, PatchFile, ReviewData};
use nit_code::patch::{changed_paths, FileDiffs};
use nit_code::tokendiff::{without_hunks, Noise};
use nit_repo::review_patch::{parts_of, Part, ReviewPatch};
use nit_repo::{categories, git};
use serde::{Deserialize, Serialize};

/// The fingerprint of one file's whole part of the patch, its `index` line too: what a viewed
/// file was remembered by before [`seen_hash`], still read so those marks hold.
fn diff_hash(file_diff: &str) -> String {
    nit_app::id::hex(&Sha1::digest(file_diff.as_bytes()))
}

/// What a viewed file is remembered by: its path and the lines its change adds and removes, what
/// the reader saw. A rebase or a moved base changes the `index` line and the hunks' line numbers,
/// not this, so a file whose own change is the same stays viewed. A part with no hunk (a binary
/// file, a mode change) has only its header to tell one version from the next.
pub(super) fn seen_hash(path: &str, part: &str) -> String {
    let Some(hunks) = part.find("\n@@").map(|at| &part[at + 1..]) else {
        return diff_hash(part);
    };
    let mut sha = Sha1::new();
    sha.update(path.as_bytes());
    for line in hunks.lines().filter(|l| l.starts_with(['+', '-', '\\'])) {
        sha.update(b"\n");
        sha.update(line.as_bytes());
    }
    nit_app::id::hex(&sha.finalize())
}

/// What `review.load` takes: the kinds of change the reader hides (`whitespace`, and kinds of
/// noise), and the fingerprint of the patch the page has, which isn't sent again while it is
/// still the one.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LoadInput {
    #[serde(default)]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<String>>"))]
    hide: Vec<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    have: Option<String>,
}

/// `review.load`: the review as it stands, each step said as it starts and ends.
pub(super) async fn load(s: Shared, input: LoadInput, say: Steps) -> Result<ReviewData, ApiError> {
    // Loaded again after a pull or an edit undone, a file may be the pull request's version now.
    marks::sync(&s, false);
    // Scanned for the patch the page is about to have; a scan kept for it is shown at once.
    super::security::scan(&s, false);
    let hide: BTreeSet<String> = input.hide.into_iter().filter(|h| !h.is_empty()).collect();
    build_review(&s, &hide, input.have.as_deref().unwrap_or_default(), &*say).await
}

/// What was sorted for the patch the page was told of (`rev`), while that patch is the one kept:
/// the page asks for its files' parts after the file list, and a patch read again since is a
/// review to reload.
fn sorted_for(s: &AppState, rev: &str) -> Result<Arc<Sorted>, ApiError> {
    s.sorted.find(|k| k.rev == rev).ok_or_else(|| {
        fail(409, "The review changed since the page read it.").code("review_changed")
    })
}

/// The patch sorted for each set of kinds hidden from it: what one page or the Launchpad sorts
/// leaves what another page was sent answerable. Only for the patch read last.
#[derive(Default)]
pub struct SortedReviews(std::sync::Mutex<Vec<Arc<Sorted>>>);

impl SortedReviews {
    fn find(&self, is: impl Fn(&Sorted) -> bool) -> Option<Arc<Sorted>> {
        lock(&self.0).iter().find(|k| is(k)).cloned()
    }

    fn keep(&self, sorted: &Arc<Sorted>) {
        let mut kept = lock(&self.0);
        kept.retain(|k| k.hide != sorted.hide && k.files.rev() == sorted.files.rev());
        kept.push(Arc::clone(sorted));
    }

    /// The patch as a page was shown it, when `files` (whose whole patch is `patch`) are what it
    /// was sorted from.
    pub(super) fn shown_of(
        &self,
        files: &Arc<ReviewPatch>,
        patch: &Arc<String>,
    ) -> Option<Arc<String>> {
        lock(&self.0).iter().find_map(|k| k.shown_of(files, patch))
    }
}

/// What `review.parts` takes: the patch the page was told of (`rev`), and the places in its list
/// of the files it wants.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PartsInput {
    rev: String,
    at: Vec<usize>,
}

/// `review.parts`: the parts of the patch the page was told of for the files at these places in
/// its list: the files about to be shown, of a patch too big to send with the list. Each is
/// written when first asked for. Null for a place the list doesn't have.
pub(super) async fn parts(s: Shared, input: PartsInput) -> Result<Vec<Option<String>>, ApiError> {
    let sorted = sorted_for(&s, &input.rev)?;
    let at = input.at;
    let parts: Vec<Option<String>> = match &sorted.hidden {
        Some(hidden) => at
            .iter()
            .map(|&i| Some(hidden.text[hidden.parts.get(i)?.at.clone()].to_owned()))
            .collect(),
        None => sorted
            .files
            .parts(at)
            .await
            .into_iter()
            .map(|p| p.map(|p| p.to_string()))
            .collect(),
    };
    Ok(parts)
}

/// What kind of file each path is, with your patterns from config.toml (`files.*`).
pub(super) async fn categorized(
    root: &Path,
    paths: &[String],
) -> std::collections::BTreeMap<String, FileCategory> {
    categories::categorize(root, paths, &ConfigFile::shared().get().config.files).await
}

/// What the loader says of the files set aside from the code: "3 tests · 1 docs", or "all code".
fn set_aside(cats: &std::collections::BTreeMap<String, FileCategory>) -> String {
    let kinds = [
        (FileCategory::Generated, "generated"),
        (FileCategory::Test, "tests"),
        (FileCategory::Docs, "docs"),
        (FileCategory::Formatting, "formatting only"),
    ]
    .iter()
    .filter_map(|(kind, name)| {
        let n = cats.values().filter(|c| *c == kind).count();
        (n > 0).then(|| format!("{n} {name}"))
    })
    .collect::<Vec<_>>();
    if kinds.is_empty() {
        "all code".to_owned()
    } else {
        kinds.join(" · ")
    }
}

/// What reading and sorting the files came to for one patch and one set of hidden kinds. It is
/// kept while git's patch is the one kept ([`AppState::files`]) and your file patterns are the
/// same: a big review's later loads skip both steps.
pub struct Sorted {
    files: Arc<ReviewPatch>,
    /// git's files without whitespace changes, when you hide those.
    spaced: Option<Arc<ReviewPatch>>,
    hide: BTreeSet<String>,
    patterns: Files,
    read: String,
    sort: String,
    all: Vec<String>,
    cats: BTreeMap<String, FileCategory>,
    /// The patch the page is sent when something is hidden: the files' patch with it left out.
    /// `None`: the page is sent the files' own, each file's part when it is about to be shown.
    hidden: Option<Hidden>,
    /// The list the page is sent: each file's header and its added and removed lines.
    list: Vec<PatchFile>,
    /// The path of each file of `list`.
    paths: Vec<String>,
    /// Where each path's part is in `files`, for the parts asked for by path.
    places: Arc<HashMap<String, usize>>,
    /// Where each path is in `list`.
    listed: HashMap<String, usize>,
    /// The fingerprint of the patch the page is sent, for the page to tell one patch from the next.
    rev: String,
}

/// The patch the page is sent when something is hidden, written whole.
struct Hidden {
    text: Arc<String>,
    parts: Vec<Part>,
}

impl Sorted {
    /// The patch as the page shows it, when `files` (whose whole patch is `patch`) are the page's.
    fn shown_of(&self, files: &Arc<ReviewPatch>, patch: &Arc<String>) -> Option<Arc<String>> {
        Arc::ptr_eq(&self.files, files).then(|| {
            self.hidden
                .as_ref()
                .map_or_else(|| Arc::clone(patch), |h| Arc::clone(&h.text))
        })
    }

    /// The files the page shows, by path.
    fn shown(&self) -> HashSet<&str> {
        self.paths.iter().map(String::as_str).collect()
    }
}

/// A patch this size or smaller is sent with the file list. A bigger one's parts are fetched a few
/// files at a time, as they are about to be shown: a 13,000-file patch is 50 MB.
const INLINE: usize = 4 << 20;

/// The path a file's part is of: its new one, its old one when deleted.
fn path_of(part: &str) -> String {
    changed_paths(part).into_iter().next().unwrap_or_default()
}

async fn sorted(s: &AppState, hide: &BTreeSet<String>, say: &Say) -> Arc<Sorted> {
    let step = Step::start(say, format!("Reading the diff against {}", s.base));
    let spaced = async {
        if hide.contains("space") {
            Some(s.files(true).await)
        } else {
            None
        }
    };
    let (files, spaced) = tokio::join!(s.files(false), spaced);
    let patterns = ConfigFile::shared().get().config.files.clone();
    let kept = s.sorted.find(|k| {
        Arc::ptr_eq(&k.files, &files)
            && k.spaced.as_ref().map(Arc::as_ptr) == spaced.as_ref().map(Arc::as_ptr)
            && k.hide == *hide
            && k.patterns == patterns
    });
    if let Some(kept) = kept {
        step.done(&kept.read);
        Step::start(say, "Sorting the files").done(&kept.sort);
        return kept;
    }
    let pieces = files.files();
    let paths: Vec<String> = pieces.iter().map(|p| path_of(p.head())).collect();
    let places = Arc::new(places_of(&paths));
    let mut seen = HashSet::new();
    let all: Vec<String> = paths
        .iter()
        .filter(|p| seen.insert(p.as_str()))
        .cloned()
        .collect();
    let read = format!(
        "{} · +{} −{}",
        plural(all.len(), "file", "files"),
        pieces.iter().map(|p| u64::from(p.add())).sum::<u64>(),
        pieces.iter().map(|p| u64::from(p.del())).sum::<u64>()
    );
    step.done(&read);

    let step = Step::start(say, "Sorting the files");
    let (hidden, formatting) = if hide.is_empty() {
        // Files that change nothing but spacing are set aside.
        let formatting: Vec<String> = pieces
            .iter()
            .zip(&paths)
            .filter(|(p, _)| p.spacing_only())
            .map(|(_, path)| path.clone())
            .collect();
        (None, formatting)
    } else {
        let hidden = without_hidden(s, &files, spaced.as_ref(), hide).await;
        (Some(hidden.0), hidden.1)
    };
    let mut cats = categories::categorize(&s.root, &all, &patterns).await;
    for p in &formatting {
        cats.insert(p.clone(), FileCategory::Formatting);
    }
    let sort = set_aside(&cats);
    step.done(&sort);
    let (list, paths, rev) = list_of(&files, paths, hidden.as_ref());
    let sorted = Arc::new(Sorted {
        files,
        spaced,
        hide: hide.clone(),
        patterns,
        read,
        sort,
        all,
        cats,
        hidden,
        listed: places_of(&paths),
        list,
        paths,
        places,
        rev,
    });
    s.sorted.keep(&sorted);
    sorted
}

/// The list the page is sent, each file's path, and the fingerprint of the patch it is of: the
/// files' own, or the patch with what you hide left out.
fn list_of(
    files: &ReviewPatch,
    paths: Vec<String>,
    hidden: Option<&Hidden>,
) -> (Vec<PatchFile>, Vec<String>, String) {
    match hidden {
        None => (
            files
                .files()
                .iter()
                .map(|p| PatchFile {
                    head: p.head().to_owned(),
                    add: p.add(),
                    del: p.del(),
                })
                .collect(),
            paths,
            files.rev().to_owned(),
        ),
        Some(h) => (
            h.parts
                .iter()
                .map(|p| PatchFile {
                    head: h.text[p.at.start..p.head].to_owned(),
                    add: p.add,
                    del: p.del,
                })
                .collect(),
            h.parts
                .iter()
                .map(|p| path_of(&h.text[p.at.clone()]))
                .collect(),
            nit_repo::review_patch::patch_hash(&h.text),
        ),
    }
}

/// The patch with what you hide left out, written whole, and the files that drop out of it:
/// they changed nothing but what is hidden.
async fn without_hidden(
    s: &AppState,
    files: &Arc<ReviewPatch>,
    spaced: Option<&Arc<ReviewPatch>>,
    hide: &BTreeSet<String>,
) -> (Hidden, Vec<String>) {
    let text = files.whole().await;
    let shown_from = match spaced {
        Some(spaced) => spaced.whole().await,
        None => Arc::clone(&text),
    };
    let kinds: Vec<Noise> = Noise::ALL
        .into_iter()
        .filter(|k| hide.contains(k.name()))
        .collect();
    let shown = if kinds.is_empty() {
        Cow::Borrowed(shown_from.as_str())
    } else {
        Cow::Owned(without_hunks(
            &shown_from,
            &s.nav.noise_hunks(&shown_from, &kinds).await,
        ))
    };
    let kept: HashSet<String> = changed_paths(&shown).into_iter().collect();
    let formatting: Vec<String> = changed_paths(&text)
        .into_iter()
        .filter(|p| !kept.contains(p))
        .collect();
    let mut patch = shown.into_owned();
    let parts = FileDiffs::new(&text);
    for p in &formatting {
        patch.push_str(parts.of(p));
    }
    let parts = parts_of(&patch);
    (
        Hidden {
            text: Arc::new(patch),
            parts,
        },
        formatting,
    )
}

/// Keeps the shape of the change the page was just sent, when it isn't the one kept: its largest
/// files' parts are written for it.
async fn keep_shape(s: &AppState, sorted: &Sorted) {
    if shape::is_kept(s, &sorted.rev) {
        return;
    }
    let sizes: Vec<(u32, u32)> = sorted.list.iter().map(|f| (f.add, f.del)).collect();
    let at = shape::largest(&sizes);
    let shown = shown_parts(sorted, &at).await;
    // A mark holds for a file's whole change too, where the page shows less of it.
    let whole = whole_if_hidden(sorted).await;
    let whole = whole.as_deref().map(|w| FileDiffs::new(w));
    let files = at
        .iter()
        .zip(shown)
        .map(|(&i, part)| {
            let path = sorted.paths[i].clone();
            let mut seen = vec![seen_hash(&path, &part)];
            if let Some(w) = &whole {
                seen.insert(0, seen_hash(&path, w.of(&path)));
            }
            seen.dedup();
            shape::Sized {
                add: sizes[i].0,
                del: sizes[i].1,
                seen,
                path,
            }
        })
        .collect();
    shape::keep(
        s,
        files,
        sorted.list.len(),
        &sorted.cats,
        sorted.rev.clone(),
    );
}

/// Where each path is in a list of paths. A path listed twice is at its last place.
fn places_of(paths: &[String]) -> HashMap<String, usize> {
    paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i))
        .collect()
}

/// Where each path's part is in `files`: kept with the review sorted from them, else found once.
fn places_in(s: &AppState, files: &Arc<ReviewPatch>) -> Arc<HashMap<String, usize>> {
    s.sorted.find(|k| Arc::ptr_eq(&k.files, files)).map_or_else(
        || {
            let paths: Vec<String> = files.files().iter().map(|p| path_of(p.head())).collect();
            Arc::new(places_of(&paths))
        },
        |k| Arc::clone(&k.places),
    )
}

/// These files' parts of the review's files, by path: written for them, if not yet. A path the
/// review doesn't change has none.
pub(super) async fn parts_for(
    s: &AppState,
    files: &Arc<ReviewPatch>,
    paths: &[String],
) -> HashMap<String, Arc<str>> {
    let places = places_in(s, files);
    let (names, at): (Vec<&String>, Vec<usize>) = paths
        .iter()
        .filter_map(|p| Some((p, *places.get(p)?)))
        .unzip();
    names
        .into_iter()
        .zip(files.parts(at).await)
        .filter_map(|(p, part)| Some((p.clone(), part?)))
        .collect()
}

/// A file's part as the page shows it: a piece of the patch with what you hide left out, or the
/// file's own part. Neither is copied.
#[derive(Clone)]
enum ShownPart<'a> {
    Of(&'a str),
    Own(Arc<str>),
}

impl std::ops::Deref for ShownPart<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Of(text) => text,
            Self::Own(text) => text,
        }
    }
}

/// The parts of the files at these places of the page's list, as the page shows them.
async fn shown_parts<'a>(sorted: &'a Sorted, at: &[usize]) -> Vec<ShownPart<'a>> {
    match &sorted.hidden {
        Some(h) => at
            .iter()
            .map(|&i| ShownPart::Of(h.parts.get(i).map_or("", |p| &h.text[p.at.clone()])))
            .collect(),
        None => sorted
            .files
            .parts(at.to_vec())
            .await
            .into_iter()
            .map(|p| p.map_or(ShownPart::Of(""), ShownPart::Own))
            .collect(),
    }
}

/// The comments the page can show: all but a finding still waiting on a file the review doesn't
/// show. Its file was renamed or deleted, often in fixing it, or is set aside: there is nothing to
/// take you to, or to answer it on. It is kept, and comes back with its file.
fn on_shown_files(
    drafts: Vec<nit_app::types::Draft>,
    shown: &HashSet<&str>,
) -> Vec<nit_app::types::Draft> {
    drafts
        .into_iter()
        .filter(|d| {
            let waiting = d.proposal.as_ref().is_some_and(|p| !p.dismissed);
            !waiting || shown.contains(d.path.as_str())
        })
        .collect()
}

/// Reads the change anew for the Launchpad: how much there is to read, with what you chose to hide
/// left out as a page leaves it out, and its rating.
pub async fn read_again(s: &AppState) {
    let prefs = nit_app::conf::page::prefs(&ConfigFile::shared().get().config);
    let hide: BTreeSet<String> = [
        (prefs.hide_whitespace, "space"),
        (prefs.hide_layout, "layout"),
        (prefs.hide_trailing_commas, "commas"),
        (prefs.hide_import_order, "imports"),
    ]
    .into_iter()
    .filter(|(is_hidden, _)| *is_hidden)
    .map(|(_, kind)| kind.to_owned())
    .collect();
    let sorted = sorted(s, &hide, &unsaid).await;
    keep_shape(s, &sorted).await;
    super::rating::rate_now(s, true).await;
}

/// The review as it stands. A page that has the patch already says so (`have`, its fingerprint)
/// and isn't sent the file list and the patch again: megabytes, each time you come back to a tab.
async fn build_review(
    s: &AppState,
    hide: &BTreeSet<String>,
    have: &str,
    say: &Say,
) -> Result<ReviewData, ApiError> {
    let seen = s.follow_branch().await;
    let sorted = sorted(s, hide, say).await;
    let all = &sorted.all;

    keep_shape(s, &sorted).await;

    let step = Step::start(say, "Placing your comments");
    let (viewed, changed_since_viewed) = viewed_in(s, &sorted).await;
    let guide = serde_json::from_value::<Vec<GuideChapter>>(s.store.setting(&guide_key(s)))
        .ok()
        .map(|saved| place_guide(&saved, all));
    let drafts = on_shown_files(s.placed_drafts().await.map_err(internal)?, &sorted.shown());
    let asks = s.place_asks().await;
    let placed = [
        (drafts.len(), "comment", "comments"),
        (asks.len(), "question", "questions"),
        (viewed.len(), "file viewed", "files viewed"),
    ]
    .iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| plural(*n, one, many))
    .collect::<Vec<_>>();
    step.done(&if placed.is_empty() {
        "none yet".to_owned()
    } else {
        placed.join(" · ")
    });

    // The files the page is sent, not ones read again after: the watcher compares against them.
    s.loaded(sorted.files.rev().to_owned(), seen);
    let same = sorted.rev == have;
    let size = sorted
        .hidden
        .as_ref()
        .map_or_else(|| sorted.files.size(), |h| h.text.len());
    let patch = if !same && size <= INLINE {
        Some(match &sorted.hidden {
            Some(h) => h.text.as_str().to_owned(),
            None => sorted.files.whole().await.as_str().to_owned(),
        })
    } else {
        None
    };
    Ok(ReviewData {
        web: git::host_web(&s.root, &s.base, s.github.forced_pr()).await,
        repo: s.root.display().to_string(),
        branch: s.branch.clone(),
        base: s.base.clone(),
        base_assumed: s.base_assumed,
        merge_base: s.merge_base().to_string(),
        files: if same {
            Vec::new()
        } else {
            sorted.list.clone()
        },
        patch,
        rev: sorted.rev.clone(),
        same,
        seen,
        categories: sorted.cats.clone(),
        drafts,
        viewed,
        changed_since_viewed,
        asks,
        guide,
        coreview: serde_json::from_value(s.store.setting(&coreview_key(s))).ok(),
    })
}

/// Where a review keeps its reading guide.
#[must_use]
pub fn guide_key(s: &AppState) -> String {
    format!("guide:{}", s.review)
}

/// Where a review keeps what its last co-review covered.
#[must_use]
pub fn coreview_key(s: &AppState) -> String {
    format!("coreview:{}", s.review)
}

/// The files viewed as they are now in `text`, and those viewed before and changed since. `shown`
/// is `text` as the page shows it, without what you hide (trailing commas, whitespace): a file is
/// still viewed when what it shows is what you saw.
pub(super) fn viewed_now(s: &AppState, text: &str, shown: &str) -> (Vec<String>, Vec<String>) {
    let (parts, shown) = (FileDiffs::new(text), FileDiffs::new(shown));
    viewed_by(s, |path| (parts.of(path), shown.of(path)))
}

/// The whole patch, when the page is shown less of it: a mark holds for a file's whole change too.
async fn whole_if_hidden(sorted: &Sorted) -> Option<Arc<String>> {
    match sorted.hidden {
        Some(_) => Some(sorted.files.whole().await),
        None => None,
    }
}

/// [`viewed_now`] for the files the page was sent: only the viewed files' parts are written.
async fn viewed_in(s: &AppState, sorted: &Sorted) -> (Vec<String>, Vec<String>) {
    let marks = s.store.viewed().unwrap_or_default();
    let at: Vec<usize> = marks
        .iter()
        .filter_map(|v| sorted.listed.get(&v.path).copied())
        .collect();
    let shown: HashMap<usize, ShownPart<'_>> = at
        .iter()
        .copied()
        .zip(shown_parts(sorted, &at).await)
        .collect();
    let whole = whole_if_hidden(sorted).await;
    let whole = whole.as_deref().map(|w| FileDiffs::new(w));
    viewed_by(s, |path| {
        let shown = sorted
            .listed
            .get(path)
            .and_then(|i| shown.get(i))
            .cloned()
            .unwrap_or(ShownPart::Of(""));
        let part = whole
            .as_ref()
            .map_or_else(|| shown.clone(), |w| ShownPart::Of(w.of(path)));
        (part, shown)
    })
}

/// The viewed files whose mark holds and those changed since, by each file's whole part and the
/// part the page shows.
fn viewed_by<P: std::ops::Deref<Target = str>>(
    s: &AppState,
    part_of: impl Fn(&str) -> (P, P),
) -> (Vec<String>, Vec<String>) {
    let mut viewed = Vec::new();
    let mut changed = Vec::new();
    for v in s.store.viewed().unwrap_or_default() {
        let (part, shown) = part_of(&v.path);
        // A file marked before hashes were kept stays viewed until marked again.
        if v.hash.as_deref().is_none_or(|h| {
            h == seen_hash(&v.path, &part)
                || h == seen_hash(&v.path, &shown)
                || h == diff_hash(&part)
        }) {
            viewed.push(v.path);
        } else if !part.is_empty() {
            changed.push(v.path);
        }
    }
    (viewed, changed)
}

/// A file's text when it was marked viewed: what changed since is shown against it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ViewedText {
    text: Option<String>,
}

/// `file.viewedText`.
pub(super) async fn viewed_text(s: Shared, input: PathInput) -> Result<ViewedText, ApiError> {
    Ok(ViewedText {
        text: s.store.viewed_text(input.path(&s)?),
    })
}

/// A file marked viewed: its part's hash as the page showed it, and its text then, to show what
/// changed since (none when too big).
struct Mark<'a> {
    path: &'a str,
    seen: String,
    content: Option<String>,
}

/// The marks for `paths` as the page that read the patch at `rev` showed them.
///
/// # Errors
/// 409 when a file's change moved on since the page read it, so nothing is recorded viewed at a
/// state nobody saw.
async fn marks_as_shown<'p>(
    s: &AppState,
    rev: &str,
    paths: &'p [String],
) -> Result<Vec<Mark<'p>>, ApiError> {
    let shown = sorted_for(s, rev)?;
    let now = s.files(false).await;
    let was = parts_for(s, &shown.files, paths).await;
    let is = if Arc::ptr_eq(&now, &shown.files) {
        was.clone()
    } else {
        parts_for(s, &now, paths).await
    };
    let at: Vec<usize> = paths
        .iter()
        .filter_map(|p| shown.listed.get(p).copied())
        .collect();
    let seen: HashMap<usize, ShownPart<'_>> = at
        .iter()
        .copied()
        .zip(shown_parts(&shown, &at).await)
        .collect();
    let hash = |parts: &HashMap<String, Arc<str>>, path: &str| {
        seen_hash(path, parts.get(path).map_or("", |p| p))
    };
    let mut marks = Vec::with_capacity(paths.len());
    for path in paths {
        if hash(&was, path) != hash(&is, path) {
            return Err(fail(
                409,
                format!("{path} changed since the page read it. Reload to see it."),
            )
            .code("review_changed"));
        }
        let content = if s.valid_path(path) {
            git::read_working(&s.root, path)
                .await
                .filter(|c| c.len() <= 2_000_000)
        } else {
            None
        };
        let part = shown
            .listed
            .get(path)
            .and_then(|i| seen.get(i))
            .map_or("", |p| &**p);
        marks.push(Mark {
            path,
            seen: seen_hash(path, part),
            content,
        });
    }
    Ok(marks)
}

#[derive(Deserialize)]
pub(super) struct Viewed {
    paths: Vec<String>,
    viewed: bool,
}

/// `PUT /viewed`: marks files viewed or not. Marked, each is remembered as the page showed it:
/// `If-Match` names the patch it read (`rev`, without what you hide), and a file whose change
/// moved on since is refused with `412 review_changed` ([`marks_as_shown`]). Every page of the
/// review hears it.
pub(super) async fn set_viewed(
    State(s): State<Shared>,
    headers: axum::http::HeaderMap,
    Json(Viewed { paths, viewed }): Json<Viewed>,
) -> ApiResult {
    if viewed {
        let rev = headers
            .get(axum::http::header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.trim()
                    .trim_start_matches("W/")
                    .trim_matches('"')
                    .to_owned()
            })
            .ok_or_else(|| fail(428, "Say which patch the page read, in If-Match."))?;
        let marks = marks_as_shown(&s, &rev, &paths).await.map_err(|e| {
            if e.code == "review_changed" {
                ApiError {
                    status: axum::http::StatusCode::PRECONDITION_FAILED,
                    ..e
                }
            } else {
                e
            }
        })?;
        for mark in marks {
            s.store
                .set_viewed(mark.path, true, Some(&mark.seen), mark.content.as_deref())
                .map_err(internal)?;
        }
    } else {
        for path in &paths {
            s.store
                .set_viewed(path, false, None, None)
                .map_err(internal)?;
        }
    }
    s.publish(&LiveEvent::Viewed { paths, viewed });
    marks::sync(&s, false);
    ok(json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::{diff_hash, on_shown_files, places_of, seen_hash};
    use nit_code::patch::changed_paths;
    use nit_repo::review_patch::{changes_only_spacing, parts_of};

    /// A file's part is found by its path once per patch, not by reading 13,000 headers on each ask.
    #[test]
    fn every_path_of_a_big_patch_is_found_at_its_place() {
        let mut paths: Vec<String> = (0..13_000).map(|i| format!("src/f{i}.ts")).collect();
        paths.push("src/f7.ts".into());
        let places = places_of(&paths);
        assert_eq!(places.len(), 13_000);
        assert_eq!(places["src/f12999.ts"], 12_999);
        // Listed twice (a rename's two halves): its last place, as the parts were read before.
        assert_eq!(places["src/f7.ts"], 13_000);
    }

    /// A co-review's finding on a migration that fixing it renamed: going through the findings
    /// went to it, and said the file wasn't in the review any more.
    #[test]
    fn a_finding_waits_only_on_a_file_the_review_shows() {
        let draft = |id: &str, path: &str, proposal: serde_json::Value| -> nit_app::types::Draft {
            serde_json::from_value(serde_json::json!({
                "id": id, "path": path, "side": "additions", "start": 1, "end": 1, "body": "b", "suggestion": null, "anchor": [],
                "proposal": proposal,
            }))
            .unwrap()
        };
        let finding = |dismissed: bool| {
            serde_json::json!({ "verdict": "CONFIRMED", "severity": "important", "trigger": null,
                "evidence": [], "guideline": null, "dismissed": dismissed })
        };
        let (waiting, dismissed) = (finding(false), finding(true));
        let patch = "\
diff --git a/b_tags.sql b/b_tags.sql
new file mode 100644
--- /dev/null
+++ b/b_tags.sql
@@ -0,0 +1 @@
+create table tags ();
diff --git a/gone.ts b/gone.ts
deleted file mode 100644
--- a/gone.ts
+++ /dev/null
@@ -1 +0,0 @@
-x
";
        let drafts = vec![
            draft("renamed-away", "a_tags.sql", waiting.clone()),
            draft("here", "b_tags.sql", waiting.clone()),
            draft("on-a-deleted-file", "gone.ts", waiting),
            draft("yours", "a_tags.sql", serde_json::Value::Null),
            draft("dismissed", "a_tags.sql", dismissed),
        ];
        let shown = changed_paths(patch);
        let ids: Vec<String> = on_shown_files(drafts, &shown.iter().map(String::as_str).collect())
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(ids, ["here", "on-a-deleted-file", "yours", "dismissed"]);
    }

    /// The files nit sets aside as reformatted are the ones git's own `-w` leaves out.
    #[test]
    fn a_file_whose_spacing_alone_changed_is_the_one_git_leaves_out_without_whitespace() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let set = ["-c", "user.name=t", "-c", "user.email=t@t"];
            let quiet = ["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];
            let out = std::process::Command::new("git")
                .args(set.iter().chain(&quiet).chain(args))
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let long =
            |first: &str, last: &str| format!("{first}\n{}{last}\n", "the same\n".repeat(20));
        let files = [
            (
                "indented",
                "if x {\ny\n}\n".into(),
                "if x {\n\t  y\n}\n".into(),
            ),
            ("joined", "a b\n".into(), "ab\n".into()),
            ("windows", "a\nb\n".into(), "a\r\nb\r\n".into()),
            ("no-last-newline", "a\nb\n".into(), "a\nb".into()),
            ("two-places", long("a  b", "c  d"), long("a b", "c d")),
            ("one-place-of-two", long("a  b", "c"), long("a b", "d")),
            ("blank-line", "a\nb\n".into(), "a\n\nb\n".into()),
            ("form-feed", "a\nb\n".into(), "a\n\u{c}b\n".into()),
            ("wrapped", "a b\nc\n".into(), "a\nb c\n".into()),
            ("moved", "a\nb\nc\n".into(), "b\nc\na\n".into()),
            ("a word", "a\n".into(), "b\n".into()),
        ];
        git(&["init", "-q"]);
        let write =
            |name: &str, text: &String| std::fs::write(dir.path().join(name), text).unwrap();
        for (name, before, _) in &files {
            write(name, before);
        }
        write("renamed", &long("a  b", "c"));
        write("run", &"a  b\n".to_owned());
        git(&["add", "."]);
        git(&["commit", "-qm", "before"]);
        for (name, _, after) in &files {
            write(name, after);
        }
        git(&["mv", "renamed", "renamed-to"]);
        write("renamed-to", &long("a b", "c"));
        write("run", &"a b\n".to_owned());
        git(&["add", "."]);
        git(&["update-index", "--chmod=+x", "run"]);
        let patch = git(&["diff", "--no-ext-diff", "--cached", "-M", "HEAD"]);
        let without = git(&["diff", "--no-ext-diff", "--cached", "-M", "-w", "HEAD"]);
        let left_out: Vec<_> = nit_code::patch::changed_paths(&patch)
            .into_iter()
            .filter(|p| !nit_code::patch::changed_paths(&without).contains(p))
            .collect();
        let only_spacing: Vec<_> = parts_of(&patch)
            .iter()
            .filter(|p| changes_only_spacing(&patch, p))
            .flat_map(|p| nit_code::patch::changed_paths(&patch[p.at.clone()]))
            .collect();
        assert_eq!(only_spacing, left_out);
        assert!(only_spacing.len() >= 5, "{only_spacing:?}");
    }

    #[test]
    fn a_viewed_file_keeps_its_mark_across_a_rebase_and_loses_it_when_its_change_does() {
        let at = |index: &str, line: u32, added: &str| {
            format!("diff --git a/a.ts b/a.ts\nindex {index} 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -{line},2 +{line},2 @@\n one\n-two\n+{added}\n")
        };
        let seen = seen_hash("a.ts", &at("1111111..2222222", 3, "deux"));
        assert_eq!(seen, seen_hash("a.ts", &at("3333333..4444444", 9, "deux")));
        assert_ne!(seen, seen_hash("a.ts", &at("1111111..2222222", 3, "zwei")));
        assert_ne!(seen, seen_hash("b.ts", &at("1111111..2222222", 3, "deux")));
        // A binary file has no hunk: its header is all there is.
        let pic = |index: &str| {
            format!("diff --git a/p.png b/p.png\nindex {index} 100644\nBinary files differ\n")
        };
        assert_ne!(
            seen_hash("p.png", &pic("1..2")),
            seen_hash("p.png", &pic("1..3"))
        );
        assert_eq!(seen_hash("p.png", &pic("1..2")), diff_hash(&pic("1..2")));
    }

    #[test]
    fn a_patch_splits_into_each_files_header_and_counts() {
        let patch = "\
diff --git a/a.ts b/a.ts
index 1111111..2222222 100644
--- a/a.ts
+++ b/a.ts
@@ -1,3 +1,4 @@
 one
-two
+deux
+--not a header
 three
diff --git a/moved.ts b/elsewhere/moved.ts
similarity index 100%
rename from moved.ts
rename to elsewhere/moved.ts
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
index 4444444..0000000
--- a/gone.rs
+++ /dev/null
@@ -1,2 +0,0 @@
-fn main() {}
--- not a header";
        let parts = parts_of(patch);
        let read: Vec<(&str, &str, u32, u32)> = parts
            .iter()
            .map(|p| {
                (
                    &patch[p.at.start..p.head],
                    &patch[p.at.clone()],
                    p.add,
                    p.del,
                )
            })
            .collect();
        assert_eq!(read.len(), 3);
        assert_eq!(
            read[0].0,
            "diff --git a/a.ts b/a.ts\nindex 1111111..2222222 100644\n--- a/a.ts\n+++ b/a.ts\n"
        );
        assert!(read[0].1.ends_with(" three\n"));
        assert_eq!((read[0].2, read[0].3), (2, 1));
        assert_eq!(
            read[1].0, read[1].1,
            "no hunks: the header is the whole part"
        );
        assert_eq!((read[1].2, read[1].3), (0, 0));
        assert!(
            read[2].1.ends_with("--- not a header"),
            "the last part runs to the end"
        );
        assert_eq!((read[2].2, read[2].3), (0, 2));
        assert!(parts_of("").is_empty());
    }
}
