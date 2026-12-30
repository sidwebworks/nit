//! A file's two sides, the base's and the working tree's: their text, sizes, a lockfile's
//! packages, and pictures with how their pixels differ.

use std::path::Path;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;
use serde_json::json;

use super::api::{fail, ok, q, ApiError, ApiResult, Q};
use super::ops::SidesInput;
use super::state::{AppState, Shared};
use nit_app::types::FileContents;
use nit_code::pixeldiff::{self, Unreadable};
use nit_repo::git;

/// `file.read`: a file's text on both sides.
pub(super) async fn file(s: Shared, input: SidesInput) -> Result<FileContents, ApiError> {
    let (path, prev) = input.sides(&s)?;
    // Worded as JavaScript's String(error) worded it.
    let old = git::read_at_ref(&s.root, &s.merge_base(), prev)
        .await
        .map_err(|e| fail(400, format!("Error: {e}")))?;
    Ok(FileContents {
        old,
        new: git::read_working(&s.root, path).await,
    })
}

/// The images the diff shows as pictures (`web/modules/diff/ui/ImageDiff.tsx` keeps the same list).
pub(super) fn image_type(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

/// A picture's own headers: its type, and no script for an SVG opened on its own in nit's origin.
pub(super) fn picture_headers(kind: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(kind));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache"),
    );
    headers
}

/// One side of a file: the old side at the merge base, the new one in the working tree.
async fn side_bytes(s: &AppState, old: bool, path: &str) -> Result<Option<Vec<u8>>, ApiError> {
    if old {
        return Ok(git::bytes_at_ref(&s.root, &s.merge_base(), path).await);
    }
    let file = git::safe_path(&s.root, path).map_err(|e| fail(400, e.to_string()))?;
    Ok(tokio::fs::read(file).await.ok())
}

/// How large a file is on each side, in bytes; null on a side that doesn't have it.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FileSizes {
    old: Option<usize>,
    new: Option<usize>,
}

/// `file.sizes`.
pub(super) async fn sizes(s: Shared, input: SidesInput) -> Result<FileSizes, ApiError> {
    let (path, prev) = input.sides(&s)?;
    let (old, new) = tokio::try_join!(side_bytes(&s, true, prev), side_bytes(&s, false, path))?;
    let size = |bytes: Option<Vec<u8>>| bytes.map(|b| b.len());
    Ok(FileSizes {
        old: size(old),
        new: size(new),
    })
}

/// `file.lockfile`: what a lockfile's change does to its packages, both sides read as `sizes`
/// reads them. Null when nit doesn't read the file, or a side doesn't parse: its lines are shown
/// instead.
pub(super) async fn lockfile(
    s: Shared,
    input: SidesInput,
) -> Result<Option<nit_repo::lockfile::Changes>, ApiError> {
    let (path, prev) = input.sides(&s)?;
    if !nit_repo::lockfile::is_lockfile(path) {
        return Ok(None);
    }
    let (old, new) = tokio::try_join!(side_bytes(&s, true, prev), side_bytes(&s, false, path))?;
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        nit_repo::lockfile::changes(&path, old.as_deref(), new.as_deref())
    })
    .await
    .map_err(|e| fail(500, e.to_string()))
}

pub(super) async fn image(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let path = q(&query, "path");
    let Some(kind) = image_type(path).filter(|_| s.valid_path(path)) else {
        return Err(fail(400, "not an image in this repo"));
    };
    let Some(bytes) = side_bytes(&s, q(&query, "side") == "old", path).await? else {
        return Err(fail(404, "not on that side"));
    };
    Ok((picture_headers(kind), bytes).into_response())
}

/// How a changed picture's pixels differ: `prev` at the merge base against `path` now, at the
/// `threshold` asked for (0 to 1, 0.1 when not given), leaving out anti-aliased edges
/// with `aa=1`. The counts as JSON, or with `mask=1` the changed pixels as a PNG to lay over the
/// picture. Remembered by both files' contents, so asking again is instant.
pub(super) async fn image_diff(State(s): State<Shared>, Query(query): Q) -> ApiResult {
    let (path, prev) = s.sides_in(&query)?;
    if image_type(path).is_none() || image_type(prev).is_none() {
        return Err(fail(400, "not an image in this repo"));
    }
    let (Some(old), Some(new)) = (
        side_bytes(&s, true, prev).await?,
        side_bytes(&s, false, path).await?,
    ) else {
        return Err(fail(404, "not on both sides"));
    };
    let threshold = q(&query, "threshold")
        .parse::<f64>()
        .ok()
        .filter(|t| t.is_finite())
        .unwrap_or(0.1);
    let answer = pixeldiff::compare_pictures(old, new, threshold, q(&query, "aa") == "1").await;
    match (answer.as_ref(), q(&query, "mask") == "1") {
        (Ok(c), true) => Ok((picture_headers("image/png"), c.mask.clone()).into_response()),
        (Ok(c), false) => ok(json!({
            "old": {"width": c.old_size.0, "height": c.old_size.1},
            "new": {"width": c.new_size.0, "height": c.new_size.1},
            "identical": c.identical,
            "count": c.count,
            "percentage": c.percentage,
        })),
        (Err(_), true) => Err(fail(404, "no pixel diff for this picture")),
        (Err(why), false) => ok(json!({"unreadable": match why {
            Unreadable::Format => "format",
            Unreadable::TooLarge => "size",
            Unreadable::Broken => "broken",
        }})),
    }
}
