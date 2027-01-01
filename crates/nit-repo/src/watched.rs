//! The working tree, watched: the OS's file events for a repository (one watch however many
//! readers), what of them can change a review ([`Filter`]), and what the checkout changes against
//! HEAD kept from them ([`checkout`]): a save in a big checkout is one path for git to look at
//! again, not the whole tree. Each whole read is kept on disk too, with the moment in the OS's file
//! events it was read at: after a restart the OS says what changed since, and only that is asked
//! of git ([`restore`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use crate::listing::names;
use std::time::Duration;

use nit_app::sync::{lock, Recent};

/// Where git keeps what a review depends on: the worktree's own git dir (its HEAD) and the common
/// dir (refs and packed-refs, shared by every worktree).
pub struct GitDirs {
    pub own: std::path::PathBuf,
    pub common: std::path::PathBuf,
}

async fn git_dirs(root: &std::path::Path) -> Option<GitDirs> {
    // One run: the review's first patch read waits for the watcher.
    let both = crate::git::out(
        root,
        ["rev-parse", "--absolute-git-dir", "--git-common-dir"],
    )
    .await;
    let (own, common) = both.split_once('\n')?;
    let (own, common) = (own.trim(), common.trim());
    if own.is_empty() || common.is_empty() {
        return None;
    }
    let common = std::path::PathBuf::from(common);
    let common = if common.is_absolute() {
        common
    } else {
        root.join(common)
    };
    Some(GitDirs {
        own: std::path::PathBuf::from(own),
        common: std::fs::canonicalize(&common).unwrap_or(common),
    })
}

/// What decides whether a file event can change a review: inside git only HEAD, the refs and
/// packed-refs (not the index, which `git status` rewrites, nor objects or logs); in the tree,
/// anything git ignores doesn't count: by a `.gitignore` in the file's folder or any above it,
/// the repository's `info/exclude`, or your own excludes file.
pub struct Filter {
    root: std::path::PathBuf,
    pub git: GitDirs,
    /// What is ignored everywhere in the repository: `info/exclude` and your excludes file.
    everywhere: ignore::gitignore::Gitignore,
    /// Each folder's own `.gitignore`, read when something under it first changes (`None`
    /// where there is none), and forgotten when a `.gitignore` changes.
    folders: std::sync::Mutex<
        std::collections::HashMap<std::path::PathBuf, Option<Arc<ignore::gitignore::Gitignore>>>,
    >,
}

impl Filter {
    #[must_use]
    pub fn new(root: &std::path::Path, git: GitDirs) -> Self {
        let mut everywhere = ignore::gitignore::GitignoreBuilder::new(root);
        // Missing files are fine: nothing is ignored by them.
        let _ = everywhere.add(git.common.join("info/exclude"));
        if let Some(yours) = ignore::gitignore::gitconfig_excludes_path() {
            let _ = everywhere.add(yours);
        }
        Self {
            root: root.to_owned(),
            everywhere: everywhere
                .build()
                .unwrap_or_else(|_| ignore::gitignore::Gitignore::empty()),
            folders: std::sync::Mutex::default(),
            git,
        }
    }

    /// Whether git ignores `path`, a path in the tree. The nearest `.gitignore` that names it
    /// decides, as in git: a deeper one can ignore what the top one doesn't, or name it back in.
    pub fn ignored(&self, path: &std::path::Path) -> bool {
        use ignore::Match;
        let is_dir = path.is_dir();
        if path.file_name().is_some_and(|n| n == ".gitignore") {
            lock(&self.folders).clear();
        }
        let above = path.ancestors().skip(1);
        for folder in above.take_while(|folder| folder.starts_with(&self.root)) {
            let cached = lock(&self.folders).get(folder).cloned();
            // Read and compiled with nothing locked: other events wait for no file.
            let own = cached.unwrap_or_else(|| {
                let mut own = ignore::gitignore::GitignoreBuilder::new(folder);
                // No .gitignore here, or one that can't be read: nothing is ignored by it.
                let built = own
                    .add(folder.join(".gitignore"))
                    .is_none()
                    .then(|| own.build().ok().map(Arc::new))
                    .flatten();
                let mut folders = lock(&self.folders);
                folders.entry(folder.to_owned()).or_insert(built).clone()
            });
            match own
                .as_ref()
                .map(|own| own.matched_path_or_any_parents(path, is_dir))
            {
                Some(Match::Ignore(_)) => return true,
                Some(Match::Whitelist(_)) => return false,
                Some(Match::None) | None => {}
            }
        }
        self.everywhere
            .matched_path_or_any_parents(path, is_dir)
            .is_ignore()
    }

    /// Whether a file event is git stopping on, or ending, a merge, a rebase, a cherry-pick or a
    /// revert. One that stops on a file a side deleted, or on a binary one, may touch nothing else.
    pub fn operation(&self, path: &std::path::Path) -> bool {
        const MARKS: [&str; 5] = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ];
        path.parent() == Some(self.git.own.as_path())
            && path
                .file_name()
                .is_some_and(|n| MARKS.iter().any(|mark| n == *mark))
    }

    pub fn matters(&self, path: &std::path::Path) -> bool {
        // In an ordinary repository the two git dirs are one folder.
        if path.parent() == Some(self.git.own.as_path())
            && path.file_name().is_some_and(|n| n == "HEAD")
        {
            return true;
        }
        if let Ok(inside) = path.strip_prefix(&self.git.common) {
            return inside.starts_with("refs") || inside == std::path::Path::new("packed-refs");
        }
        if path.starts_with(&self.git.own) {
            return false;
        }
        let Ok(inside) = path.strip_prefix(&self.root) else {
            return false;
        };
        // A .git folder or file in the tree that isn't one of the two above: nothing that matters.
        if inside.components().any(|c| c.as_os_str() == ".git") {
            return false;
        }
        !self.ignored(path)
    }

    /// Whether a file event can change the patch: what matters to a review, and the index, where
    /// a file staged or unstaged moves between the tracked files and the new ones.
    pub fn changes_patch(&self, path: &std::path::Path) -> bool {
        let index = path.parent() == Some(self.git.own.as_path())
            && path.file_name().is_some_and(|n| n == "index");
        index || self.matters(path)
    }
}

/// The longest a watch may take to start: a huge tree is walked, on inotify.
const WATCH_START: Duration = Duration::from_secs(30);

/// A watcher that calls `heard` for each change to a file (not yet watching any). By default Linux
/// also reports a file being opened or read, which nit does itself each time it looks.
///
/// # Errors
/// When the OS won't make a watcher.
fn file_watcher(
    heard: impl Fn(notify::Result<notify::Event>) + Send + 'static,
) -> notify::Result<notify::RecommendedWatcher> {
    let changes = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
    notify::Watcher::new(heard, changes)
}

// ---------- what the checkout changes, kept

/// What the checkout changes against HEAD: git's `diff --raw -z --no-abbrev HEAD` record of each
/// tracked file it changes, and the files git neither tracks nor ignores, by path.
#[derive(Default)]
struct Checkout {
    /// The commit it was read against.
    head: Option<gix::ObjectId>,
    /// The index's paths it was read with: a file staged or unstaged is tracked or not.
    tracked: Tracked,
    changed: BTreeMap<String, Vec<u8>>,
    untracked: BTreeSet<String>,
}

/// The moments reads began at, and the newest one a checkout was kept on disk with.
#[derive(Default)]
struct Marks {
    began: std::collections::VecDeque<(std::time::Instant, crate::history::Mark)>,
    kept: Option<u64>,
}

impl Marks {
    fn began(&mut self, mark: crate::history::Mark) {
        if self.began.len() >= 64 {
            self.began.pop_front();
        }
        self.began.push_back((std::time::Instant::now(), mark));
    }

    /// The newest moment a read began at that is [`SETTLE`] old: every event before it has been
    /// heard, and read by now.
    fn settled(&mut self) -> Option<crate::history::Mark> {
        let mut settled = None;
        while let Some((at, mark)) = self.began.front() {
            if at.elapsed() < SETTLE {
                break;
            }
            settled = Some(*mark);
            self.began.pop_front();
        }
        settled
    }

    /// Whether a checkout as it was at `mark` is newer than the one kept: it is kept from now.
    fn keep(&mut self, mark: crate::history::Mark) -> bool {
        if self.kept.is_some_and(|kept| kept >= mark.id) {
            return false;
        }
        self.kept = Some(mark.id);
        true
    }
}

/// Which files are tracked: a fingerprint of the index's paths, and the index file's own checksum
/// as it was before they were read (an index file with that checksum has those paths: no need to
/// read 78,000 of them again).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tracked {
    paths: u64,
    file: Option<[u8; 20]>,
}

/// What file events said since the checkout was last read.
#[derive(Default)]
struct Heard {
    /// Paths in the tree, relative to it.
    paths: BTreeSet<String>,
    /// Everything is read again: an ignore file changed, the OS lost events, or a path isn't text.
    all: bool,
    /// The index was written: its paths may be others now.
    index: bool,
}

/// Paths past this many are read as the whole checkout: one git run takes them all.
const MOST_PATHS: usize = 500;

/// The longest the OS's record of file events is read for after a restart, before the checkout
/// is read whole instead. Tests wait longer: on a machine busy with other tests the record takes
/// more than 150 ms, and a test of the read back would read whole instead.
const REPLAY_WAIT: Duration = if cfg!(test) {
    Duration::from_secs(5)
} else {
    Duration::from_millis(150)
};

/// How long after a moment every event before it has been heard: a checkout read since then is
/// kept on disk with that moment. Events arrive in milliseconds; this leaves room for a busy
/// machine.
const SETTLE: Duration = Duration::from_secs(2);

/// The most repositories watched at once; the one used longest ago is let go first.
const MOST_WATCHED: usize = 8;

/// A repository being watched: its file events, and what they say of its checkout.
pub struct Watched {
    root: PathBuf,
    filter: Filter,
    heard: Mutex<Heard>,
    kept: tokio::sync::Mutex<Checkout>,
    /// How many times the whole checkout was read.
    wholes: std::sync::atomic::AtomicUsize,
    /// Read back from disk after a restart, and not kept again since: the next [`read_ahead`]
    /// keeps it with a moment of this run, so the next restart reads back less.
    restored: std::sync::atomic::AtomicBool,
    /// The moments reads began at, oldest first, for keeping a read with ([`Watched::settled`]),
    /// and the last one kept.
    marks: Mutex<Marks>,
    /// Reading it back was tried: once a watch.
    restoring: std::sync::atomic::AtomicBool,
    events: tokio::sync::broadcast::Sender<PathBuf>,
    /// Dropped, the OS stops reporting.
    _watcher: notify::RecommendedWatcher,
}

/// The repositories watched.
static WATCHED: LazyLock<Mutex<Recent<PathBuf, Arc<Watched>>>> =
    LazyLock::new(|| Mutex::new(Recent::new(MOST_WATCHED)));

/// How many file events a reader may fall behind by before it is told it missed some.
const EVENTS_KEPT: usize = 4096;

impl Watched {
    /// The filter its events are read with.
    #[must_use]
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// Each path a file event names from now on, unfiltered. A reader that falls behind is told
    /// it lagged: something changed it didn't hear.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<PathBuf> {
        self.events.subscribe()
    }

    /// Takes in one file event: what it may have changed is looked at again on the next read.
    fn hear(&self, path: &Path, rescan: bool) {
        // Decided before the lock: it reads ignore files and the index.
        let change = if rescan {
            Change::All
        } else {
            self.change_of(path)
        };
        let mut heard = lock(&self.heard);
        match change {
            Change::Nothing => {}
            Change::Index => heard.index = true,
            Change::All => heard.all = true,
            Change::Path(name) => {
                heard.paths.insert(name);
            }
        }
    }

    /// What a file event at `path` changes of what is read.
    fn change_of(&self, path: &Path) -> Change {
        let git = &self.filter.git;
        if path.parent() == Some(git.own.as_path()) {
            // HEAD's commit is read again each time; refs, objects and logs change no file.
            return if path.file_name().is_some_and(|n| n == "index") {
                Change::Index
            } else {
                Change::Nothing
            };
        }
        if path == git.common.join("info/exclude") {
            return Change::All;
        }
        if path.starts_with(&git.own) || path.starts_with(&git.common) {
            return Change::Nothing;
        }
        let Ok(inside) = path.strip_prefix(&self.root) else {
            return Change::Nothing;
        };
        if inside.components().any(|c| c.as_os_str() == ".git") {
            return Change::Nothing;
        }
        if path.file_name().is_some_and(|n| n == ".gitignore") {
            return Change::All;
        }
        let Some(name) = inside.to_str().map(|n| n.replace('\\', "/")) else {
            return Change::All;
        };
        if name.is_empty() {
            return Change::All;
        }
        // A build writing where git ignores changes no file of the review, unless git tracks
        // the file all the same.
        if self.filter.ignored(path) && !tracked(&self.root, &name) {
            return Change::Nothing;
        }
        Change::Path(name)
    }
}

/// What one file event changes of what the next read looks at.
enum Change {
    Nothing,
    /// The index was written.
    Index,
    /// Everything is read again.
    All,
    /// One path in the tree, relative to it.
    Path(String),
}

/// Watches the repository at `root` and reads its checkout now, apart from any review's first
/// read: later reads look only at what changed since.
pub async fn read_ahead(root: &Path) {
    if let Some(w) = watch(root).await {
        if w.restored.swap(false, std::sync::atomic::Ordering::SeqCst) {
            // Then the read it was restored by is settled: kept with its moment.
            tokio::time::sleep(SETTLE).await;
        }
        let _ = read(&w).await;
    }
}

/// Starts watching the repository at `root`, if it isn't already. Its checkout is first read
/// when a review asks for it: [`read_ahead`] reads it sooner. `None` when the OS won't watch it
/// (its watch limit hit, say): it is read afresh each time instead.
pub async fn watch(root: &Path) -> Option<Arc<Watched>> {
    if let Some(w) = watched(root) {
        return Some(w);
    }
    let git = git_dirs(root).await?;
    let filter = Filter::new(root, git);
    let (events, _) = tokio::sync::broadcast::channel(EVENTS_KEPT);
    let at = root.to_owned();
    let made = tokio::time::timeout(
        WATCH_START,
        tokio::task::spawn_blocking(move || start(&at, filter, events)),
    )
    .await
    .ok()?
    .ok()??;
    let mut all = lock(&WATCHED);
    // Another read started one meanwhile: that one is kept.
    if let Some(w) = all.get(root) {
        return Some(Arc::clone(w));
    }
    all.insert(root.to_owned(), Arc::clone(&made));
    drop(all);
    Some(made)
}

/// The repository at `root`, while it is watched.
fn watched(root: &Path) -> Option<Arc<Watched>> {
    lock(&WATCHED).get(root).map(Arc::clone)
}

/// Sets up the OS's watch of the tree and of the git dirs outside it. Blocking: on inotify a
/// recursive watch walks the tree.
fn start(
    root: &Path,
    filter: Filter,
    events: tokio::sync::broadcast::Sender<PathBuf>,
) -> Option<Arc<Watched>> {
    use notify::Watcher;
    // Events before it is made come before its first read, which sees what they changed.
    let me: Arc<std::sync::OnceLock<std::sync::Weak<Watched>>> = Arc::default();
    let to = Arc::clone(&me);
    let tell = events.clone();
    let mut watcher = file_watcher(move |event| {
        let Some(w) = to.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        // An error, or events the OS lost: readers hear of it as a change at the top of the tree.
        let Ok(event) =
            event
                .map_err(|_| ())
                .and_then(|e| if e.need_rescan() { Err(()) } else { Ok(e) })
        else {
            w.hear(Path::new(""), true);
            let _ = tell.send(w.root.clone());
            return;
        };
        for path in event.paths {
            w.hear(&path, false);
            let _ = tell.send(path);
        }
    })
    .ok()?;
    watcher.watch(root, notify::RecursiveMode::Recursive).ok()?;
    // A worktree's git dirs live outside it.
    for dir in [&filter.git.own, &filter.git.common] {
        if !dir.starts_with(root) {
            let _ = watcher.watch(dir, notify::RecursiveMode::NonRecursive);
        }
    }
    let refs = filter.git.common.join("refs");
    if !refs.starts_with(root) {
        let _ = watcher.watch(&refs, notify::RecursiveMode::Recursive);
    }
    let made = Arc::new(Watched {
        root: root.to_owned(),
        filter,
        heard: Mutex::default(),
        kept: tokio::sync::Mutex::default(),
        wholes: std::sync::atomic::AtomicUsize::new(0),
        restored: std::sync::atomic::AtomicBool::new(false),
        marks: Mutex::default(),
        restoring: std::sync::atomic::AtomicBool::new(false),
        events,
        _watcher: watcher,
    });
    let _ = me.set(Arc::downgrade(&made));
    Some(made)
}

/// What the checkout changes against HEAD, as `git diff --raw -z --no-abbrev HEAD` lists it, and
/// the files it adds, as `git ls-files -z --others --exclude-standard` does, from the watch of
/// `root`: only the paths heard of since the last read are looked at again. `None` when `root`
/// isn't watched, isn't read yet, or git fails: the caller asks git about the whole checkout.
/// Not read here when it isn't yet: git's two listings asked apart let the patch start on the
/// sooner one, where a whole read waits for both ([`read_ahead`] reads it after the first open).
/// One kept on disk is read back, and what changed since read again.
pub(crate) async fn checkout(root: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    let w = if let Some(w) = watched(root) {
        w
    } else {
        // Not watched yet: watched now if a checkout of it is kept.
        let r = root.to_owned();
        tokio::task::spawn_blocking(move || crate::kept::checkout(&r))
            .await
            .ok()
            .flatten()?;
        watch(root).await?
    };
    {
        let mut kept = w.kept.lock().await;
        if kept.head.is_none() {
            if w.restoring.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return None;
            }
            *kept = restore(&w).await?;
        }
    }
    read(&w).await
}

/// The checkout as it was last read whole before a restart, with each path the OS says changed
/// since then heard of, for [`read`] to look at again. `None` when there is none kept, HEAD or
/// what is tracked is another now, or the OS can't say what changed.
async fn restore(w: &Watched) -> Option<Checkout> {
    let (r, index) = (w.root.clone(), w.filter.git.own.join("index"));
    let (was, head, tracked, changed) = tokio::task::spawn_blocking(move || {
        // The OS names each path as it is on disk: a folder reached through a link would hear
        // nothing of its own.
        if std::fs::canonicalize(&r).ok()? != r {
            return None;
        }
        let (mark, was) = Checkout::decode(&crate::kept::checkout(&r)?)?;
        // Ignored paths count here too (a build's output): room for those.
        let changed = crate::history::since(&r, mark, REPLAY_WAIT, MOST_PATHS * 4);
        let same_file = index_checksum(&index).is_some_and(|sum| Some(sum) == was.tracked.file);
        let tracked = if same_file {
            Some(was.tracked.paths)
        } else {
            tracked_paths(&r, &index).map(|t| t.paths)
        };
        Some((was, head_of(&r), tracked, changed))
    })
    .await
    .ok()??;
    if head? != was.head? || tracked? != was.tracked.paths {
        return None;
    }
    for path in changed? {
        w.hear(&path, false);
    }
    w.restored.store(true, std::sync::atomic::Ordering::SeqCst);
    Some(was)
}

/// nit wrote to the tree itself: the next read looks at the whole checkout, not waiting for the
/// OS to report what it wrote.
pub fn forget(root: &Path) {
    if let Some(w) = watched(root) {
        lock(&w.heard).all = true;
    }
}

async fn read(w: &Watched) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut kept = w.kept.lock().await;
    // Taken before what was heard is: an event after it is heard again after a restart.
    let mark = crate::history::now(&w.root);
    let heard = std::mem::take(&mut *lock(&w.heard));
    let read_again = async {
        let (r, file, index) = (w.root.clone(), w.filter.git.own.join("index"), heard.index);
        let (commit, tracked) = tokio::task::spawn_blocking(move || {
            (head_of(&r), index.then(|| tracked_paths(&r, &file)))
        })
        .await
        .ok()?;
        let whole = kept.head.is_none()
            || heard.all
            || commit != kept.head
            || tracked.is_some_and(|t| t.map(|t| t.paths) != Some(kept.tracked.paths))
            || heard.paths.len() > MOST_PATHS;
        if let Some(Some(tracked)) = tracked {
            // The same paths, in an index written again (`git status` does): its checksum now.
            kept.tracked = tracked;
        }
        if whole {
            *kept = read_whole(w).await?;
        } else if !heard.paths.is_empty() {
            read_paths(&w.root, &mut kept, &heard.paths).await?;
        }
        Some(whole)
    };
    let Some(whole) = read_again.await else {
        // Read whole next time.
        *kept = Checkout::default();
        return None;
    };
    // Read whole, it is as it was at `mark`: git read every file after it. Read by paths, as it
    // was at a moment whose events have all been heard, and read since.
    let keep = if whole {
        mark
    } else {
        lock(&w.marks).settled()
    };
    if let Some(keep) = keep.filter(|keep| lock(&w.marks).keep(*keep)) {
        crate::kept::keep_checkout(&w.root, kept.encode(keep));
    }
    if let Some(mark) = mark {
        lock(&w.marks).began(mark);
    }
    let mut own = Vec::new();
    for record in kept.changed.values() {
        own.extend_from_slice(record);
    }
    let mut untracked = Vec::new();
    for name in &kept.untracked {
        untracked.extend_from_slice(name.as_bytes());
        untracked.push(0);
    }
    Some((own, untracked))
}

impl Checkout {
    /// The checkout as bytes, with the moment it was read at, for keeping on disk.
    fn encode(&self, mark: crate::history::Mark) -> Vec<u8> {
        let mut out = vec![CHECKOUT_FORMAT];
        out.extend_from_slice(&mark.id.to_le_bytes());
        out.extend_from_slice(&mark.record);
        out.extend_from_slice(&self.tracked.paths.to_le_bytes());
        out.extend_from_slice(&self.tracked.file.unwrap_or_default());
        let mut field = |bytes: &[u8]| {
            out.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_le_bytes());
            out.extend_from_slice(bytes);
        };
        field(
            self.head
                .map_or_else(String::new, |h| h.to_hex().to_string())
                .as_bytes(),
        );
        field(
            &self
                .changed
                .values()
                .flatten()
                .copied()
                .collect::<Vec<u8>>(),
        );
        let mut untracked = Vec::new();
        for name in &self.untracked {
            untracked.extend_from_slice(name.as_bytes());
            untracked.push(0);
        }
        field(&untracked);
        out
    }

    /// What [`Self::encode`] wrote; `None` for anything else.
    fn decode(bytes: &[u8]) -> Option<(crate::history::Mark, Self)> {
        let (&format, mut rest) = bytes.split_first()?;
        if format != CHECKOUT_FORMAT {
            return None;
        }
        let mut take = |n: usize| -> Option<&[u8]> {
            let (taken, left) = rest.split_at_checked(n)?;
            rest = left;
            Some(taken)
        };
        let id = u64::from_le_bytes(take(8)?.try_into().ok()?);
        let record = take(16)?.try_into().ok()?;
        let paths = u64::from_le_bytes(take(8)?.try_into().ok()?);
        let file: [u8; 20] = take(20)?.try_into().ok()?;
        let tracked = Tracked {
            paths,
            file: (file != [0; 20]).then_some(file),
        };
        let mut field = || {
            let n = u32::from_le_bytes(take(4)?.try_into().ok()?);
            take(usize::try_from(n).ok()?)
        };
        let head = gix::ObjectId::from_hex(field()?).ok()?;
        let changed = records(field()?)?.into_iter().collect();
        let untracked = names(field()?)?;
        if !rest.is_empty() {
            return None;
        }
        let checkout = Self {
            head: Some(head),
            tracked,
            changed,
            untracked,
        };
        Some((crate::history::Mark { id, record }, checkout))
    }
}

/// The layout of a checkout kept on disk: another is read whole again.
const CHECKOUT_FORMAT: u8 = 1;

/// The commit HEAD is at.
fn head_of(root: &Path) -> Option<gix::ObjectId> {
    crate::git::with_repo(root, |r| r.head_id().ok().map(gix::Id::detach))
}

/// Whether the index has `path`: git tracks it.
fn tracked(root: &Path, path: &str) -> bool {
    use gix::bstr::ByteSlice;
    crate::git::with_repo(root, |r| {
        let index = r.index_or_empty().ok()?;
        index.entry_by_path(path.as_bytes().as_bstr()).map(|_| ())
    })
    .is_some()
}

/// Which files are tracked, from the index at `index` (the repository at `root`'s).
fn tracked_paths(root: &Path, index: &Path) -> Option<Tracked> {
    // Before the paths: an index written again between the two has another checksum, and is read
    // again next time.
    let file = index_checksum(index);
    let paths = crate::git::with_repo(root, |r| {
        let index = r.index_or_empty().ok()?;
        let mut hash = xxhash_rust::xxh3::Xxh3::new();
        for entry in index.entries() {
            hash.update(entry.path(&index));
            hash.update(b"\0");
        }
        Some(hash.digest())
    })?;
    Some(Tracked { paths, file })
}

/// The checksum git ends the index file with: `None` when there is none (`index.skipHash`
/// writes zeros) or the file can't be read.
fn index_checksum(index: &Path) -> Option<[u8; 20]> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(index).ok()?;
    file.seek(SeekFrom::End(-20)).ok()?;
    let mut sum = [0; 20];
    file.read_exact(&mut sum).ok()?;
    (sum != [0; 20]).then_some(sum)
}

/// The whole checkout, read by git.
async fn read_whole(w: &Watched) -> Option<Checkout> {
    w.wholes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let root = &w.root;
    let (r, index) = (root.clone(), w.filter.git.own.join("index"));
    let facts = tokio::task::spawn_blocking(move || (head_of(&r), tracked_paths(&r, &index)));
    let changed = crate::listing::changed_from_head(root, &[]);
    let untracked = crate::listing::untracked(root, &[]);
    let (facts, changed, untracked) = tokio::join!(facts, changed, untracked);
    let (head, tracked) = facts.ok()?;
    let (changed, untracked) = (changed?, untracked?);
    Some(Checkout {
        head: Some(head?),
        tracked: tracked?,
        changed: records(&changed)?.into_iter().collect(),
        untracked: names(&untracked)?,
    })
}

/// The checkout's records for these paths (and anything under them), read again by git.
async fn read_paths(root: &Path, kept: &mut Checkout, paths: &BTreeSet<String>) -> Option<()> {
    let asked: Vec<String> = paths.iter().cloned().collect();
    let (changed, untracked) = tokio::join!(
        crate::listing::changed_from_head(root, &asked),
        crate::listing::untracked(root, &asked),
    );
    let changed = records(&changed?)?;
    let untracked: BTreeSet<String> = names(&untracked?)?;
    for path in paths {
        // Sorted, a path's own and those under it come together: from it to just past "path/".
        let end = format!("{path}0");
        for k in under(
            kept.changed
                .range(path.clone()..end.clone())
                .map(|(k, _)| k),
            path,
        ) {
            kept.changed.remove(&k);
        }
        for k in under(kept.untracked.range(path.clone()..end), path) {
            kept.untracked.remove(&k);
        }
    }
    kept.changed.extend(changed);
    kept.untracked.extend(untracked);
    Some(())
}

/// The keys from `path` to the last one under it, for taking out.
fn under<'a>(keys: impl Iterator<Item = &'a String>, path: &str) -> Vec<String> {
    let folder = format!("{path}/");
    keys.filter(|k| *k == path || k.starts_with(&folder))
        .cloned()
        .collect()
}

/// Each record of a `diff --raw -z` listing by the path it is of (a rename's or copy's new one),
/// as its bytes; `None` when a name isn't text or a record doesn't read.
fn records(listing: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut fields = listing.split(|b| *b == 0).peekable();
    let mut out = Vec::new();
    while let Some(meta) = fields.next() {
        if meta.is_empty() && fields.peek().is_none() {
            break;
        }
        if !meta.starts_with(b":") {
            return None;
        }
        let status = meta.rsplit(|b| *b == b' ').next()?.first()?;
        let names = if matches!(status, b'R' | b'C') { 2 } else { 1 };
        let mut record = meta.to_vec();
        record.push(0);
        let mut path = String::new();
        for _ in 0..names {
            let name = fields.next()?;
            record.extend_from_slice(name);
            record.push(0);
            path = String::from_utf8(name.to_vec()).ok()?;
        }
        out.push((path, record));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::*;

    use crate::git::tests::git;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["config", "user.email", "t@t"]);
        git(d, &["config", "user.name", "t"]);
        std::fs::write(d.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(d.join("a.rs"), "fn a() {}\n").unwrap();
        git(d, &["add", "-A"]);
        git(d, &["commit", "-qm", "base"]);
        dir
    }

    #[tokio::test]
    async fn only_what_can_change_a_review_matters() {
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let filter = Filter::new(&root, git_dirs(&root).await.unwrap());
        assert!(filter.matters(&root.join("a.rs")));
        assert!(filter.matters(&root.join("new/b.rs")));
        assert!(
            !filter.matters(&root.join("target/debug/nit")),
            "build output"
        );
        assert!(filter.matters(&root.join(".git/HEAD")));
        assert!(filter.matters(&root.join(".git/refs/heads/main")));
        assert!(filter.matters(&root.join(".git/refs/remotes/origin/main")));
        assert!(filter.matters(&root.join(".git/packed-refs")));
        assert!(
            !filter.matters(&root.join(".git/index")),
            "git status rewrites it"
        );
        assert!(
            filter.changes_patch(&root.join(".git/index")),
            "a staged file moves in the patch"
        );
        assert!(filter.changes_patch(&root.join("a.rs")));
        assert!(!filter.changes_patch(&root.join("target/debug/nit")));
        assert!(filter.operation(&root.join(".git/MERGE_HEAD")));
        assert!(filter.operation(&root.join(".git/rebase-merge")));
        assert!(!filter.operation(&root.join(".git/index")));
        assert!(!filter.operation(&root.join("MERGE_HEAD")));
        assert!(!filter.matters(&root.join(".git/objects/ab/cdef")));
        assert!(!filter.matters(&root.join(".git/logs/HEAD")));
    }

    /// A folder's own .gitignore counts as the one at the top does: a build that writes where
    /// only a deeper one ignores must not have the patch read again for every file.
    #[tokio::test]
    async fn a_folders_own_gitignore_decides_what_matters_under_it() {
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("crates/app/src")).unwrap();
        std::fs::write(root.join("crates/.gitignore"), "out/\n!out/keep.txt\n").unwrap();
        let filter = Filter::new(&root, git_dirs(&root).await.unwrap());
        assert!(!filter.matters(&root.join("crates/out/debug/nit.o")));
        assert!(!filter.matters(&root.join("crates/app/out/x")));
        assert!(
            filter.matters(&root.join("crates/out/keep.txt")),
            "named back in"
        );
        assert!(filter.matters(&root.join("crates/app/src/main.rs")));
        assert!(filter.matters(&root.join("out/x")), "only under crates");
        // A .gitignore that changes is read again.
        std::fs::write(root.join("crates/.gitignore"), "").unwrap();
        assert!(filter.matters(&root.join("crates/.gitignore")));
        assert!(filter.matters(&root.join("crates/out/debug/nit.o")));
    }

    /// Reading a file isn't a change to it. Linux reports both, and nit reads the tree itself to
    /// see what changed: heard, each look would call for the next.
    #[tokio::test]
    async fn reading_a_file_is_not_an_event() {
        use notify::Watcher;
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = file_watcher(move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        watcher
            .watch(&root, notify::RecursiveMode::Recursive)
            .unwrap();
        // Every path heard about up to a file written now, however late a busy machine reports it.
        let heard_until = |name: &str| {
            let marker = root.join(name);
            std::fs::write(&marker, "").unwrap();
            let mut heard = Vec::new();
            while !heard.contains(&marker) {
                let event = rx.recv_timeout(Duration::from_secs(20)).unwrap();
                heard.extend(event.unwrap().paths);
            }
            heard.retain(|p| *p != marker);
            heard
        };
        // The new repository's own files, which may still be on their way.
        heard_until("before");
        std::fs::read(root.join("a.rs")).unwrap();
        std::fs::read_dir(&root).unwrap().for_each(drop);
        let heard = heard_until("after");
        assert!(!heard.contains(&root.join("a.rs")), "{heard:?}");
        assert!(!heard.contains(&root), "{heard:?}");
    }

    #[tokio::test]
    async fn file_events_arrive_for_tracked_files_and_not_for_ignored_ones() {
        use notify::Watcher;
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let filter = Arc::new(Filter::new(&root, git_dirs(&root).await.unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let f = Arc::clone(&filter);
        let mut watcher = file_watcher(move |e| {
            for p in e.map_or_default(|e| e.paths) {
                if f.matters(&p) {
                    let _ = tx.send(p);
                }
            }
        })
        .unwrap();
        watcher
            .watch(&root, notify::RecursiveMode::Recursive)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/out.o"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(rx.try_recv().is_err(), "ignored build output wakes nothing");
        std::fs::write(root.join("a.rs"), "fn a() { 3 }\n").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(got.ends_with("a.rs"));
    }

    /// What git itself says the checkout changes and adds, without touching the index.
    fn gits(root: &Path) -> (Vec<u8>, Vec<u8>) {
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .current_dir(root)
                .output()
                .unwrap()
                .stdout
        };
        (
            run(&[
                "diff",
                "--no-ext-diff",
                "--raw",
                "-z",
                "--no-abbrev",
                "HEAD",
            ]),
            run(&["ls-files", "-z", "--others", "--exclude-standard"]),
        )
    }

    /// Reads the kept checkout until it is git's, as events arrive; fails after 20 s.
    async fn reads_as_git(root: &Path) {
        let want = gits(root);
        for _ in 0..200 {
            if checkout(root).await.as_ref() == Some(&want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let got = checkout(root).await;
        panic!(
            "kept {:?}\ngit  {:?}",
            got.map(|(a, b)| (
                String::from_utf8_lossy(&a).into_owned(),
                String::from_utf8_lossy(&b).into_owned()
            )),
            (
                String::from_utf8_lossy(&want.0),
                String::from_utf8_lossy(&want.1)
            )
        );
    }

    /// Changes made while nit wasn't running are there when the checkout is first read.
    #[tokio::test]
    async fn a_checkout_changed_before_it_was_watched_reads_as_it_is() {
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.rs"), "fn a() { 1 }\n").unwrap();
        std::fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
        // Watched but not read yet: the review asks git itself, not waiting for a whole read.
        watch(&root).await.unwrap();
        assert_eq!(checkout(&root).await, None);
        read_ahead(&root).await;
        assert_eq!(checkout(&root).await, Some(gits(&root)));
        assert!(!gits(&root).0.is_empty() && !gits(&root).1.is_empty());
    }

    /// Stops watching `root` and forgets what was read of it, as a restart does.
    #[cfg(target_os = "macos")]
    fn stop(root: &Path) {
        lock(&WATCHED).remove(root);
    }

    #[cfg(target_os = "macos")]
    fn whole_reads(root: &Path) -> usize {
        watched(root)
            .unwrap()
            .wholes
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// After a restart the checkout is read back from disk, and only what the OS says changed
    /// while nit was stopped is asked of git again: edits, new files, deletions, a new folder.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn after_a_restart_only_what_changed_meanwhile_is_read_again() {
        let store = tempfile::tempdir().unwrap();
        crate::kept::keep_now(&store.path().join("parts.redb"));
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.rs"), "fn a() { 1 }\n").unwrap();
        std::fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
        read_ahead(&root).await;
        reads_as_git(&root).await;
        crate::kept::flush();

        stop(&root);
        std::fs::write(root.join("a.rs"), "fn a() { 2 }\n").unwrap();
        std::fs::remove_file(root.join("new.rs")).unwrap();
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join("lib/b.rs"), "fn b() {}\n").unwrap();
        assert_eq!(checkout(&root).await, Some(gits(&root)));
        assert_eq!(whole_reads(&root), 0, "read back, not read whole");

        // Kept again after the first screen, with a moment of this run, not read whole: the
        // next restart reads back from there.
        let before = kept_mark(&root);
        read_ahead(&root).await;
        crate::kept::flush();
        assert_eq!(whole_reads(&root), 0);
        assert!(kept_mark(&root) > before);
        stop(&root);
        std::fs::write(root.join("a.rs"), "fn a() { 3 }\n").unwrap();
        assert_eq!(checkout(&root).await, Some(gits(&root)));
        assert_eq!(whole_reads(&root), 0);
    }

    #[cfg(target_os = "macos")]
    fn kept_mark(root: &Path) -> u64 {
        Checkout::decode(&crate::kept::checkout(root).unwrap())
            .unwrap()
            .0
            .id
    }

    /// A commit made while nit was stopped moves HEAD: what was kept is another commit's, and the
    /// review asks git, as on a first open.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn after_a_restart_on_another_commit_git_is_asked() {
        let store = tempfile::tempdir().unwrap();
        crate::kept::keep_now(&store.path().join("parts.redb"));
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.rs"), "fn a() { 1 }\n").unwrap();
        read_ahead(&root).await;
        reads_as_git(&root).await;
        crate::kept::flush();

        stop(&root);
        git(&root, &["commit", "-qam", "more"]);
        assert_eq!(checkout(&root).await, None);
        assert_eq!(checkout(&root).await, None, "tried once");
        read_ahead(&root).await;
        reads_as_git(&root).await;
    }

    #[test]
    fn a_kept_checkout_reads_back_as_it_was_written() {
        let checkout = Checkout {
            head: gix::ObjectId::from_hex(b"0123456789012345678901234567890123456789").ok(),
            tracked: Tracked {
                paths: 7,
                file: Some([9; 20]),
            },
            changed: records(
                b":100644 100644 aa bb M\0a.rs\0:100644 100644 cc dd R087\0old\0new\0",
            )
            .unwrap()
            .into_iter()
            .collect(),
            untracked: names(b"x.rs\0dir/y.rs\0").unwrap(),
        };
        let mark = crate::history::Mark {
            id: 42,
            record: [3; 16],
        };
        let bytes = checkout.encode(mark);
        let (again_mark, again) = Checkout::decode(&bytes).unwrap();
        assert_eq!(again_mark, mark);
        assert_eq!(
            (again.head, again.tracked, &again.changed, &again.untracked),
            (
                checkout.head,
                checkout.tracked,
                &checkout.changed,
                &checkout.untracked
            )
        );
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Checkout::decode(&longer).is_none());
        assert!(Checkout::decode(&bytes[..bytes.len() - 1]).is_none());
        let mut other = bytes;
        other[0] = CHECKOUT_FORMAT + 1;
        assert!(Checkout::decode(&other).is_none());
    }

    /// Edits, new files, deletions and whole folders are each read again by their own path; a
    /// build writing where git ignores is not heard at all.
    #[tokio::test]
    async fn the_kept_checkout_follows_each_change_by_its_paths() {
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("lib/deep")).unwrap();
        std::fs::write(root.join("lib/deep/b.rs"), "fn b() {}\n").unwrap();
        std::fs::write(root.join("lib/c.rs"), "fn c() {}\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "lib"]);
        read_ahead(&root).await;
        let w = watched(&root).unwrap();
        reads_as_git(&root).await;
        let wholes = w.wholes.load(std::sync::atomic::Ordering::SeqCst);

        std::fs::write(root.join("a.rs"), "fn a() { 2 }\n").unwrap();
        reads_as_git(&root).await;
        std::fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/out.o"), "x").unwrap();
        reads_as_git(&root).await;
        std::fs::remove_dir_all(root.join("lib")).unwrap();
        reads_as_git(&root).await;
        std::fs::remove_file(root.join("new.rs")).unwrap();
        std::fs::write(root.join("a.rs"), "fn a() {}\n").unwrap();
        reads_as_git(&root).await;
        assert!(lock(&w.heard)
            .paths
            .iter()
            .all(|p| !p.starts_with("target")));
        assert_eq!(
            w.wholes.load(std::sync::atomic::Ordering::SeqCst),
            wholes,
            "read by their paths, not whole"
        );
    }

    /// A file staged or committed changes what is tracked, or what HEAD is: read again whole.
    #[tokio::test]
    async fn staging_and_committing_are_read_again() {
        let dir = repo();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        read_ahead(&root).await;
        reads_as_git(&root).await;
        std::fs::write(root.join("new.rs"), "fn new() {}\n").unwrap();
        std::fs::write(root.join("a.rs"), "fn a() { 3 }\n").unwrap();
        reads_as_git(&root).await;
        git(&root, &["add", "new.rs"]);
        reads_as_git(&root).await;
        git(&root, &["commit", "-qam", "more"]);
        reads_as_git(&root).await;
        git(&root, &["reset", "-q", "--soft", "HEAD~"]);
        reads_as_git(&root).await;
        git(&root, &["rm", "-q", "--cached", "new.rs"]);
        reads_as_git(&root).await;
    }
}
