//! A merge, rebase, cherry-pick or revert stopped on conflicts (`nit-repo`, `resolve.rs`): what is
//! unmerged, one path's three sides, and the writes that resolve a path or put it back.

use std::collections::HashSet;

use axum::extract::{Query, State};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use nit_core::Chunk;
use serde::Deserialize;
use serde_json::{json, Value};

use super::api::{fail, ok, q, ApiError, ApiResult, Q};
use super::ops::PathInput;
use super::sides::{image_type, picture_headers};
use super::state::Shared;
use nit_app::conf::file::ConfigFile;
use nit_app::types::FileCategory;
use nit_repo::categories;
use nit_repo::proposals::{self, Checks};
use nit_repo::resolve::{self, Take, Unmerged, UnmergedKind};

fn regions(chunks: &[Chunk]) -> usize {
    chunks
        .iter()
        .filter(|c| matches!(c, Chunk::Conflict { .. }))
        .count()
}

/// What is unmerged, and a side's picture. One path's sides and checking a resolution are asked
/// over `/api/v1/events` (`conflict.file`, `conflict.staged`, `conflict.check`).
pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/conflicts", get(conflicts))
        .route("/conflicts/picture", get(picture))
}

/// The writes that settle a path, start it over, stage it, or start or abort a merge.
pub(super) fn writing_routes() -> Router<Shared> {
    Router::new()
        .route("/conflicts/resolve", post(resolve))
        .route("/conflicts/start-over", post(start_over))
        .route("/conflicts/generated", post(generated_file))
        .route("/conflicts/stage", post(stage))
        .route("/conflicts/merge", post(start_merge))
        .route("/conflicts/abort", post(abort_merge))
}

/// Which of `paths` a tool writes, by the review's own answer: .gitattributes, the reader's
/// `files.*` patterns, the conventions and a file's own header. Such a file is made again,
/// never merged.
async fn generated(s: &Shared, paths: &[String]) -> HashSet<String> {
    let yours = ConfigFile::shared().get().config.files.clone();
    categories::categorize(&s.root, paths, &yours)
        .await
        .into_iter()
        .filter(|(path, kind)| *kind == FileCategory::Generated && proposals::made_again(path))
        .map(|(path, _)| path)
        .collect()
}

/// What git is in the middle of and every path it left unmerged, with the ones nit resolved;
/// `operation` is null when the repository is in none.
pub(super) async fn conflicts(State(s): State<Shared>) -> ApiResult {
    let operation = resolve::operation(&s.root).await;
    let resolved = resolve::resolved(&s.root, operation.as_ref()).await;
    if operation.is_none() {
        return ok(Conflicts {
            operation,
            files: Vec::new(),
        });
    }
    let paths = resolve::unmerged(&s.root).await;
    // A path nit resolved that is in conflict again (put back outside nit) is listed once.
    let resolved: Vec<_> = resolved
        .into_iter()
        .filter(|r| !paths.iter().any(|p| p.path == r.path))
        .collect();
    let mut named: Vec<String> = paths.iter().map(|p| p.path.clone()).collect();
    named.extend(resolved.iter().map(|r| r.path.clone()));
    let generated = generated(&s, &named).await;
    // Every path merged at once, each kept by its blobs: asking again costs nothing. A
    // generated one is not merged at all.
    let merges: Vec<_> = paths
        .iter()
        .map(|path| {
            let (root, path, skip) = (s.root.clone(), path.clone(), generated.contains(&path.path));
            tokio::spawn(async move {
                if skip {
                    None
                } else {
                    resolve::merged(&root, &path).await
                }
            })
        })
        .collect();
    let mut files = Vec::with_capacity(named.len());
    for (p, merge) in paths.iter().zip(merges) {
        let regions = merge.await.ok().flatten().map(|c| regions(&c));
        files.push(ConflictPath {
            path: p.path.clone(),
            kind: Some(p.kind()),
            regions,
            resolved: false,
            generated: generated.contains(&p.path),
            made: None,
        });
    }
    files.extend(resolved.into_iter().map(|r| ConflictPath {
        generated: generated.contains(&r.path) || r.made.is_some(),
        path: r.path,
        kind: None,
        regions: None,
        resolved: true,
        made: r.made,
    }));
    // What a tool writes comes last: it is made from the rest.
    files.sort_by_key(|f| f.generated);
    ok(Conflicts { operation, files })
}

/// What git stopped in, and the paths it left unmerged (`/api/conflicts`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Conflicts {
    operation: Option<resolve::Operation>,
    files: Vec<ConflictPath>,
}

/// A path git left unmerged, or one nit resolved and can put back (`resolved`). `regions` is null
/// for a path with no text to merge. A `generated` file is one a tool writes: it is listed last
/// and never merged. `made` says where one stands after a side was taken: stale until the tool
/// makes it again, unstaged once it has, then done.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct ConflictPath {
    path: String,
    /// Null for a path nit resolved.
    kind: Option<UnmergedKind>,
    regions: Option<usize>,
    resolved: bool,
    generated: bool,
    made: Option<resolve::Made>,
}

async fn unmerged(s: &Shared, path: &str) -> Result<Unmerged, ApiError> {
    resolve::unmerged(&s.root)
        .await
        .into_iter()
        .find(|p| p.path == path)
        .ok_or_else(|| fail(409, "This file is no longer in conflict."))
}

/// `conflict.file`: one unmerged path: its sides merged by lines, and who last changed it on
/// each.
pub(super) async fn file(s: Shared, input: PathInput) -> Result<ConflictFile, ApiError> {
    let operation = resolve::operation(&s.root)
        .await
        .ok_or_else(|| fail(409, "The merge ended outside nit."))?;
    let path = unmerged(&s, &input.path).await?;
    let made_by_tool = generated(&s, std::slice::from_ref(&path.path)).await;
    let made_by_tool = made_by_tool.contains(&path.path);
    let file = resolve::file(&s.root, &operation, &path, made_by_tool).await;
    // Each conflict carries what a rule makes of it, if one applies.
    let mut rules = file.rules.iter();
    let chunks = file.chunks.as_ref().map(|chunks| {
        chunks
            .iter()
            .map(|c| match c {
                Chunk::Same(same) => ConflictChunk::Same { same: same.clone() },
                Chunk::Conflict {
                    base,
                    ours,
                    theirs,
                    lines,
                } => ConflictChunk::Conflict {
                    base: base.clone(),
                    ours: ours.clone(),
                    theirs: theirs.clone(),
                    lines: *lines,
                    rule: rules.next().and_then(Option::as_ref).map(|p| ConflictRule {
                        name: p.rule,
                        text: p.text.clone(),
                    }),
                },
            })
            .collect::<Vec<_>>()
    });
    // A file nobody calls generated, whose merges have never been its two sides put together.
    let remade = match chunks {
        Some(_) if !made_by_tool => proposals::remade(&s.root, &path.path).await,
        _ => None,
    };
    Ok(ConflictFile {
        kind: path.kind(),
        path: path.path,
        chunks,
        generated: made_by_tool,
        remade,
        versions: file.versions,
        seen: file.seen,
        last: file.last,
    })
}

/// One unmerged path (`conflict.file`). `chunks` is null when a side is missing or binary.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct ConflictFile {
    path: String,
    kind: UnmergedKind,
    chunks: Option<Vec<ConflictChunk>>,
    /// A tool writes this file: its chunks are null, and it takes a side whole.
    generated: bool,
    /// Set when the file's own history says a tool writes it, though nothing calls it generated:
    /// of its last `merges` merges that changed it on both sides, `novel` committed lines neither
    /// side had. A guess, for the reader to confirm.
    remade: Option<proposals::Remade>,
    /// Without `chunks`, what each side has instead: ours, theirs.
    versions: Option<[resolve::Version; 2]>,
    /// The working file as read: sent back with a write, which is refused if it changed.
    seen: String,
    /// The last commit that changed the path on each side: ours, theirs.
    last: [Option<resolve::Label>; 2],
}

/// A run of a merged file: lines the merge settles, or lines each side changed its own way.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(untagged)]
pub(super) enum ConflictChunk {
    Same {
        same: String,
    },
    Conflict {
        base: String,
        ours: String,
        theirs: String,
        /// Where the region starts (1-based) in the base, in ours and in theirs.
        lines: [usize; 3],
        /// What a rule resolves it to, when one applies: same, reformat, apart or entries.
        rule: Option<ConflictRule>,
    },
}

#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct ConflictRule {
    name: &'static str,
    text: String,
}

/// `conflict.staged`: what the result of a path nit resolved changes on each side.
pub(super) async fn staged(s: Shared, input: PathInput) -> Result<resolve::Staged, ApiError> {
    resolve::staged(&s.root, &input.path)
        .await
        .map_err(|why| fail(409, why))
}

/// The picture a side has (`side`, ours or theirs) of a path in conflict, or had of one resolved.
pub(super) async fn picture(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let path = q(&query, "path");
    let kind = image_type(path).ok_or_else(|| fail(400, "not an image"))?;
    let path = match unmerged(&s, path).await {
        Ok(path) => path,
        Err(why) => resolve::sides_before(&s.root, path).await.ok_or(why)?,
    };
    let bytes = resolve::side_bytes(&s.root, &path, q(&query, "side") == "ours")
        .await
        .ok_or_else(|| fail(404, "not on that side"))?;
    Ok((picture_headers(kind), bytes).into_response())
}

/// Says an unmerged file is one a tool writes, in the repository's own `.nit/config.toml`, so
/// the answer is the team's once that file is committed.
pub(super) async fn generated_file(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    let path = unmerged(&s, body["path"].as_str().unwrap_or_default()).await?;
    s.own_write(async { nit_repo::project::add_generated(&s.root, &path.path).await })
        .await
        .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true, "file": nit_repo::project::FILE}))
}

/// Writes a path's result (`text`), or takes a side or deletes it (`take`), and stages it.
pub(super) async fn resolve(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    let path = body["path"].as_str().unwrap_or_default();
    let take = match (body["text"].as_str(), body["take"].as_str()) {
        (Some(text), _) => Take::Text(text.to_owned()),
        (None, Some("ours")) => Take::Ours,
        (None, Some("theirs")) => Take::Theirs,
        (None, Some("delete")) => Take::Delete,
        _ => return Err(fail(400, "nothing to write")),
    };
    let made_by_tool = generated(&s, &[path.to_owned()]).await.contains(path);
    let seen = body["seen"].as_str().unwrap_or_default();
    // nit's own write: not a change underneath the review.
    s.own_write(resolve::resolve(&s.root, path, take, seen, made_by_tool))
        .await
        .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true}))
}

/// Stages a file nit resolved as it is now: a generated one, after the tool made it again.
pub(super) async fn stage(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    // A file staged can read differently in the patch (one that was untracked).
    s.own_write(resolve::stage(
        &s.root,
        body["path"].as_str().unwrap_or_default(),
    ))
    .await
    .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true}))
}

/// Starts merging the review's base into its branch, stopped before the commit.
pub(super) async fn start_merge(State(s): State<Shared>) -> ApiResult {
    resolve::start_merge(&s.root, &s.base)
        .await
        .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true}))
}

/// Ends the merge under way, the checkout back as it was before it.
pub(super) async fn abort_merge(State(s): State<Shared>) -> ApiResult {
    resolve::abort_merge(&s.root)
        .await
        .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true}))
}

/// Puts a path nit resolved back in conflict, as it was.
pub(super) async fn start_over(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    s.own_write(resolve::start_over(
        &s.root,
        body["path"].as_str().unwrap_or_default(),
    ))
    .await
    .map_err(|why| fail(409, why))?;
    ok(json!({"ok": true}))
}

/// `conflict.check`: a result for an unmerged path, before it is written.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ConflictCheckInput"))]
pub struct CheckInput {
    pub path: String,
    pub text: String,
}

/// `conflict.check`: what code can tell is wrong with a result before it is written.
pub(super) async fn check(s: Shared, input: CheckInput) -> Result<Checks, ApiError> {
    let path = unmerged(&s, &input.path).await?;
    let (root, text) = (s.root.clone(), input.text);
    let checks = tokio::task::spawn_blocking(move || resolve::check(&root, &path, &text))
        .await
        .unwrap_or_default();
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A path nit resolved has an empty kind; one git left unmerged says how, as git does.
    #[test]
    fn a_resolved_path_has_an_empty_kind() {
        let files = [
            ConflictPath {
                path: "a.ts".into(),
                kind: Some(UnmergedKind::BothModified),
                regions: Some(2),
                resolved: false,
                generated: false,
                made: None,
            },
            ConflictPath {
                path: "pnpm-lock.yaml".into(),
                kind: None,
                regions: None,
                resolved: true,
                generated: true,
                made: Some(resolve::Made::Stale),
            },
        ];
        assert_eq!(
            json!(files),
            json!([
                {"path": "a.ts", "kind": "both-modified", "regions": 2, "resolved": false, "generated": false, "made": null},
                {"path": "pnpm-lock.yaml", "kind": null, "regions": null, "resolved": true, "generated": true, "made": "stale"},
            ])
        );
        let none = Conflicts {
            operation: None,
            files: Vec::new(),
        };
        assert_eq!(json!(none), json!({"operation": null, "files": []}));
    }

    /// Lines the merge settles are `{same}`; a conflict has its three sides, where it starts, and
    /// the rule that resolves it or null.
    #[test]
    fn a_chunk_is_settled_lines_or_a_conflict() {
        let chunks = [
            ConflictChunk::Same { same: "a\n".into() },
            ConflictChunk::Conflict {
                base: "b\n".into(),
                ours: "c\n".into(),
                theirs: "d\n".into(),
                lines: [2, 2, 3],
                rule: None,
            },
            ConflictChunk::Conflict {
                base: String::new(),
                ours: "x\n".into(),
                theirs: "y\n".into(),
                lines: [4, 4, 5],
                rule: Some(ConflictRule {
                    name: "apart",
                    text: "x\ny\n".into(),
                }),
            },
        ];
        assert_eq!(
            json!(chunks),
            json!([
                {"same": "a\n"},
                {"base": "b\n", "ours": "c\n", "theirs": "d\n", "lines": [2, 2, 3], "rule": null},
                {"base": "", "ours": "x\n", "theirs": "y\n", "lines": [4, 4, 5], "rule": {"name": "apart", "text": "x\ny\n"}},
            ])
        );
    }
}
