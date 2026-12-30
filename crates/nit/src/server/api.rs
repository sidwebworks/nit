//! How a handler answers and reads its request: RFC 9457 problem bodies for every refusal, and the
//! checks on what the page sends. `plans/http-api-v1.md` is the contract.

use std::borrow::Cow;
use std::collections::HashMap;

use axum::extract::Query;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use nit_app::term;

/// The media type of every refusal.
pub const PROBLEM_JSON: &str = "application/problem+json";

/// A refusal: its status, a stable `code` for code to read, `detail` for people, and whether the
/// same request may succeed later (`transient`).
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: Cow<'static, str>,
    pub detail: String,
    pub transient: bool,
    /// Seconds to wait before asking again, when the server knows.
    pub retry_after: Option<u64>,
    /// The licence state, on a `402`. Boxed: a refusal is in every handler's `Result`, kept small.
    pub locked: Option<Box<Value>>,
    /// A GitHub sign-in refusal.
    pub signed_out: bool,
}

/// A refusal as it is sent: `application/problem+json`, over HTTP and in a WebSocket `problem`
/// frame alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Problem {
    /// `urn:nit:problem:<code>`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The status's reason phrase.
    pub title: String,
    pub status: u16,
    /// What went wrong, in words for the page to show.
    pub detail: String,
    /// What code reads: stable from one version to the next.
    pub code: String,
    /// The same request may succeed later, with the same `Idempotency-Key`.
    pub is_transient: bool,
    /// The licence state, on a `402 locked`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "{ locked: string }"))]
    pub locked: Option<Value>,
    /// GitHub refused because nit isn't signed in there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub signed_out: Option<bool>,
}

/// The code a status has when the handler names none.
fn code_of(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "bad_request",
        401 => "signed_out",
        402 => "locked",
        403 => "forbidden",
        404 => "not_found",
        408 => "timeout",
        409 => "conflict",
        410 => "gone",
        412 => "precondition_failed",
        413 => "too_large",
        415 => "unsupported_media_type",
        422 => "unprocessable",
        428 => "precondition_required",
        429 => "rate_limited",
        502 => "upstream_failed",
        503 => "unavailable",
        504 => "upstream_timeout",
        _ if status.is_client_error() => "bad_request",
        _ => "internal",
    }
}

/// Whether a status says to try again later when the handler doesn't say.
fn transient_by_default(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504)
}

impl ApiError {
    /// A refusal with `status`, its default code, and `detail`.
    #[must_use]
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            code: Cow::Borrowed(code_of(status)),
            detail: detail.into(),
            transient: transient_by_default(status),
            retry_after: None,
            locked: None,
            signed_out: false,
        }
    }

    #[must_use]
    pub fn code(mut self, code: &'static str) -> Self {
        self.code = Cow::Borrowed(code);
        self
    }

    #[must_use]
    pub fn transient(mut self, transient: bool) -> Self {
        self.transient = transient;
        self
    }

    #[must_use]
    pub fn retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    #[must_use]
    pub fn locked(mut self, state: Value) -> Self {
        self.locked = Some(Box::new(state));
        self
    }

    #[must_use]
    pub fn signed_out(mut self) -> Self {
        self.signed_out = true;
        self
    }

    /// The body sent for it.
    #[must_use]
    pub fn problem(&self) -> Problem {
        Problem {
            kind: format!("urn:nit:problem:{}", self.code),
            title: self.status.canonical_reason().unwrap_or("Error").to_owned(),
            status: self.status.as_u16(),
            detail: self.detail.clone(),
            code: self.code.to_string(),
            is_transient: self.transient,
            locked: self.locked.as_deref().cloned(),
            signed_out: self.signed_out.then_some(true),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.problem())).into_response();
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
        if let Some(seconds) = self.retry_after {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

/// A refusal with `status` and its default code.
#[must_use]
pub fn fail(status: u16, message: impl Into<String>) -> ApiError {
    ApiError::new(
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        message,
    )
}

pub type ApiResult = Result<Response, ApiError>;

/// `?fresh=1` (or `true`) on a read: an answer asked now, not one nit kept.
#[derive(Debug, Default, Deserialize)]
pub struct Fresh {
    #[serde(default)]
    fresh: Option<String>,
}

impl Fresh {
    #[must_use]
    pub fn asked(&self) -> bool {
        matches!(self.fresh.as_deref(), Some("1" | "true"))
    }
}

/// Every handler answers through `ApiResult`, so a plain answer is wrapped too.
#[allow(clippy::unnecessary_wraps)]
pub fn ok(value: impl serde::Serialize) -> ApiResult {
    Ok(Json(value).into_response())
}

/// Something went wrong in nit itself: logged where nit runs, never sent to the page.
pub fn internal(e: impl std::fmt::Display) -> ApiError {
    term::error(&anyhow::anyhow!("{e}"));
    fail(
        500,
        "Something went wrong in nit. Details are in the terminal where it's running.",
    )
}

pub(super) type Q = Query<HashMap<String, String>>;

pub(super) fn q<'a>(query: &'a HashMap<String, String>, key: &str) -> &'a str {
    query.get(key).map_or("", String::as_str)
}

pub(super) fn valid_node_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '=' | '-'))
}

pub(super) fn valid_name(name: &str) -> bool {
    (1..=200).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn body(e: ApiError) -> (StatusCode, axum::http::HeaderMap, Value) {
        let response = e.into_response();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        (
            parts.status,
            parts.headers,
            serde_json::from_slice(&bytes).unwrap(),
        )
    }

    #[tokio::test]
    async fn a_refusal_is_a_problem_with_a_stable_code() {
        let (status, headers, json) =
            body(fail(409, "a.ts changed since the page read it.").code("review_changed")).await;
        assert_eq!(status, 409);
        assert_eq!(headers[header::CONTENT_TYPE], PROBLEM_JSON);
        assert_eq!(
            json,
            serde_json::json!({
                "type": "urn:nit:problem:review_changed",
                "title": "Conflict",
                "status": 409,
                "detail": "a.ts changed since the page read it.",
                "code": "review_changed",
                "isTransient": false,
            })
        );
    }

    #[tokio::test]
    async fn an_upstream_failure_is_transient_and_says_when_to_retry() {
        let (status, headers, json) = body(fail(503, "busy").retry_after(2)).await;
        assert_eq!(status, 503);
        assert_eq!(headers[header::RETRY_AFTER], "2");
        assert_eq!(json["code"], "unavailable");
        assert_eq!(json["isTransient"], true);
        let (_, _, json) = body(fail(400, "no")).await;
        assert_eq!(json["isTransient"], false);
        assert_eq!(json["code"], "bad_request");
    }
}
