//! Who knows the code the review changes (`nit-repo`, `people.rs`): a file's owners for its
//! header, a file's people for the pane beside the code, and the reviewers to suggest. Read from
//! the review's base, and kept in memory: the base changes only when the branch moves.
//! nit only shows them: nothing here writes to the forge.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::api::{fail, ApiError};
use super::ops::{NoInput, PathInput};
use super::state::{AppState, Shared};
use nit_app::sync::{lock, Recent};
use nit_code::patch::Kind;
use nit_repo::people::{self, Codeowners, FileExperts, Known, LineAuthors, Role, Suggestions};

/// Files whose people are kept at most; past it the one asked for longest ago is let go, and read
/// again when asked.
const KEPT_FILES: usize = 500;
/// How long the pull request's state may take to say who you and its author are: it is usually
/// kept, and asked for as the review opens.
const GITHUB_WAIT: Duration = Duration::from_secs(2);

type Ranges = Vec<(u32, u32)>;
/// Something read for one merge base (or a key made of one), kept until it moves.
type KeptFor<K, T> = tokio::sync::Mutex<Option<(K, T)>>;
/// A file's people, by its merge base and path, with the ranges they were read for and the last
/// version of the patch that touched those ranges.
type KeptFiles = Recent<(Arc<str>, String), Kept>;

struct Kept {
    rev: String,
    ranges: Ranges,
    people: Arc<FileExperts>,
}

/// What is kept of who knows the review's code.
pub struct People {
    /// The CODEOWNERS file at a merge base, read once for it; none when it has none.
    owners: KeptFor<Arc<str>, Option<Arc<Codeowners>>>,
    /// The suggestions, by the merge base and the paths they were made for, and the last
    /// version of the patch that had those paths; the lock is held while they are worked out, so
    /// one reading serves every request waiting for it.
    suggested: KeptFor<(String, String), Arc<Suggestions>>,
    /// A file's people: an edit that touches other lines reads them again.
    files: Mutex<KeptFiles>,
}

impl Default for People {
    fn default() -> Self {
        Self {
            owners: KeptFor::default(),
            suggested: KeptFor::default(),
            files: Mutex::new(Recent::new(KEPT_FILES)),
        }
    }
}

/// The CODEOWNERS file at the review's merge base.
async fn codeowners(s: &AppState) -> Option<Arc<Codeowners>> {
    let base = s.merge_base();
    let mut kept = s.people.owners.lock().await;
    if let Some((_, owners)) = kept.as_ref().filter(|(at, _)| *at == base) {
        return owners.clone();
    }
    let owners = people::codeowners(&s.root, &base).await.map(Arc::new);
    *kept = Some((base, owners.clone()));
    owners
}

/// What CODEOWNERS says of a file: the file it was read from (null where the repository has
/// none), the rule that decides (null where none matches) and the owners it names (none: the file
/// is unowned).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct FileOwners {
    file: Option<String>,
    rule: Option<String>,
    owners: Vec<String>,
}

fn file_owners(owners: Option<&Codeowners>, path: &str) -> FileOwners {
    let owned = owners.and_then(|file| file.of(path));
    FileOwners {
        file: owners.map(|file| file.file.clone()),
        rule: owned.as_ref().map(|o| o.rule.to_owned()),
        owners: owned.map_or_else(Vec::new, |o| o.owners.to_vec()),
    }
}

/// Who knows one file of the review (`file.people`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct FilePeople {
    owners: FileOwners,
    experts: Arc<FileExperts>,
}

/// `file.owners`: the owners of one file, for its header: no history is read.
pub(super) async fn owners(s: Shared, input: PathInput) -> Result<FileOwners, ApiError> {
    let path = input.path(&s)?;
    Ok(file_owners(codeowners(&s).await.as_deref(), path))
}

/// The change's authors and you: by git, and by GitHub when the pull request's state says.
async fn known(s: &AppState) -> Known {
    let mut known = Known::of(&s.root, &s.merge_base()).await;
    if let Ok(gh) = tokio::time::timeout(GITHUB_WAIT, s.github.current(false)).await {
        if let Some(ready) = gh.ready() {
            known.add_login(&ready.viewer, Role::You);
            if let Some(author) = &ready.author {
                known.add_login(&author.login, Role::Author);
            }
        }
    }
    known
}

/// `file.people`: who knows one file: its owners, who last changed the lines the review touches,
/// and who keeps it. Read when the file's people are shown, never for every file.
pub(super) async fn file_people(s: Shared, input: PathInput) -> Result<FilePeople, ApiError> {
    let path = input.path(&s)?;
    let files = s.files(false).await;
    let key = (s.merge_base(), path.to_owned());
    // The same patch touches the same lines: finding a file's part in 13,000 takes a fifth of a
    // second.
    let same = lock(&s.people.files)
        .get(&key)
        .filter(|k| k.rev == files.rev())
        .map(|k| Arc::clone(&k.people));
    let experts = match same {
        Some(people) => people,
        None => read_file_people(&s, &files, key).await?,
    };
    let owners = file_owners(codeowners(&s).await.as_deref(), path);
    Ok(FilePeople { owners, experts })
}

/// Who knows the file `key` names, for the lines this patch touches: read again only when they
/// are other lines than last time.
async fn read_file_people(
    s: &AppState,
    files: &Arc<nit_repo::review_patch::ReviewPatch>,
    key: (Arc<str>, String),
) -> Result<Arc<FileExperts>, ApiError> {
    let path = key.1.as_str();
    let part = super::review::parts_for(s, files, &[path.to_owned()])
        .await
        .remove(path)
        .unwrap_or_else(|| Arc::from(""));
    let Some(diff) = nit_code::patch::parse(&part).into_iter().next() else {
        return Err(fail(404, "This file isn't part of the review."));
    };
    let ranges = touched(&diff);
    let rev = files.rev().to_owned();
    if let Some(kept) = lock(&s.people.files)
        .get_mut(&key)
        .filter(|k| k.ranges == ranges)
    {
        kept.rev = rev;
        return Ok(Arc::clone(&kept.people));
    }
    // A deleted file's part names it by its old name; a renamed one by both.
    let at_base = match diff.kind {
        Kind::New => None,
        _ => Some(diff.prev_name.clone().unwrap_or_else(|| diff.name.clone())),
    };
    let known = known(s).await;
    let read = people::file_experts(&s.root, &key.0, at_base.as_deref(), path, &ranges, &known);
    let people = Arc::new(read.await);
    let read_for = Kept {
        rev,
        ranges,
        people: Arc::clone(&people),
    };
    lock(&s.people.files).insert(key, read_for);
    Ok(people)
}

/// `file.lineAuthors`: who last changed each line of one file of the review: the checkout's
/// lines, and the base's lines the change removes. Read when blame is shown or a person is
/// picked, for the open file only; the page keeps it for the patch it was read for.
pub(super) async fn line_authors(s: Shared, input: PathInput) -> Result<LineAuthors, ApiError> {
    let path = input.path(&s)?;
    let files = s.files(false).await;
    let part = super::review::parts_for(&s, &files, &[path.to_owned()])
        .await
        .remove(path)
        .unwrap_or_else(|| Arc::from(""));
    let Some(diff) = nit_code::patch::parse(&part).into_iter().next() else {
        return Err(fail(404, "This file isn't part of the review."));
    };
    let at_base = match diff.kind {
        Kind::New => None,
        _ => Some(diff.prev_name.clone().unwrap_or_else(|| diff.name.clone())),
    };
    let base = s.merge_base();
    let (known, removed) = (known(&s).await, removed(&diff));
    let read = people::line_authors(&s.root, &base, path, at_base.as_deref(), &removed, &known);
    Ok(read.await)
}

/// The base's lines the change removes, as ranges.
fn removed(diff: &nit_code::patch::FileDiff) -> Ranges {
    diff.changes()
        .filter(|c| c.change.deletions > 0)
        .map(|c| (c.old_line, c.old_line + c.change.deletions - 1))
        .collect()
}

/// The base's lines the change touches, as ranges: the lines it removes or replaces, and for
/// lines it only adds, the base's lines on either side of them.
fn touched(diff: &nit_code::patch::FileDiff) -> Ranges {
    diff.changes()
        .map(|c| match c.change.deletions {
            0 => (c.old_line.saturating_sub(1).max(1), c.old_line),
            n => (c.old_line, c.old_line + n - 1),
        })
        .collect()
}

/// `people.suggested`: two or three reviewers for the review, and why each.
pub(super) async fn suggested(s: Shared, _: NoInput) -> Result<Arc<Suggestions>, ApiError> {
    Ok(suggestions(&s).await)
}

/// The suggestions, worked out once for a merge base and the paths the review changes. The
/// warm-up asks after the first screen (`daemon.rs`), so the pane opens on them.
pub async fn suggestions(s: &AppState) -> Arc<Suggestions> {
    let base = s.merge_base();
    let rev = s.files(false).await.rev().to_owned();
    let mut kept = s.people.suggested.lock().await;
    // The same patch has the same paths: listing 13,000 of them again takes a fifth of a second.
    if let Some((_, v)) = kept.as_ref().filter(|((_, at), _)| *at == rev) {
        return Arc::clone(v);
    }
    let paths = s.changed_paths().await;
    let key = format!(
        "{base}\0{:032x}",
        xxhash_rust::xxh3::xxh3_128(paths.join("\0").as_bytes())
    );
    if let Some(((_, at), v)) = kept.as_mut().filter(|((k, _), _)| *k == key) {
        rev.clone_into(at);
        return Arc::clone(v);
    }
    let (owners, known) = tokio::join!(codeowners(s), known(s));
    let found = people::suggest(&s.root, &base, &paths, owners.as_deref(), &known).await;
    let made = Arc::new(found);
    *kept = Some(((key, rev), Arc::clone(&made)));
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges_of(patch: &str) -> Ranges {
        touched(&nit_code::patch::parse(patch)[0])
    }

    #[test]
    fn the_removed_lines_are_those_the_change_takes_out_or_replaces() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,6 +1,7 @@\n one\n-two\n-three\n+2\n four\n five\n+new\n six\n";
        assert_eq!(removed(&nit_code::patch::parse(patch)[0]), [(2, 3)]);
    }

    #[test]
    fn the_touched_lines_are_those_removed_and_those_around_what_is_only_added() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,6 +1,7 @@\n one\n-two\n-three\n+2\n four\n five\n+new\n six\n";
        assert_eq!(ranges_of(patch), [(2, 3), (5, 6)]);
        // Lines added at the top have only the line after them.
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,3 @@\n+zero\n one\n two\n";
        assert_eq!(ranges_of(patch), [(1, 1)]);
    }

    /// A file's owners are the CODEOWNERS file and rule that name them, null when none do; its
    /// people are those owners and its experts.
    #[test]
    fn a_files_people_are_its_owners_and_its_experts() {
        assert_eq!(
            serde_json::json!(file_owners(None, "src/a.ts")),
            serde_json::json!({"file": null, "rule": null, "owners": []})
        );
        let experts = Arc::new(FileExperts {
            folder: Some("src/".into()),
            ..FileExperts::default()
        });
        let people = FilePeople {
            owners: file_owners(None, "src/a.ts"),
            experts,
        };
        assert_eq!(
            serde_json::json!(people),
            serde_json::json!({
                "owners": {"file": null, "rule": null, "owners": []},
                "experts": {"people": [], "lines": 0, "commits": 0, "folder": "src/", "cut": false, "slow": false},
            })
        );
    }
}
