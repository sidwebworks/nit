//! GitHub's REST and GraphQL APIs for one host and token, and the token: the one saved in nit,
//! else the GitHub CLI's own.

use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use nit_app::keychain;
use nit_app::types;

use crate::fetch::Origin;
use crate::git::Remote;

/// A failed call, in GitHub's words: the page shows these messages.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ApiError {
    /// An error status, or no response at all (status 500, as octokit has it).
    #[error("{message}")]
    Http { status: u16, message: String },
    #[error("{0}")]
    Graphql(String),
    /// An answer that isn't the shape asked for: `Debug` has what the parser made of it.
    #[error("GitHub's answer wasn't one nit can read. Try again, or update nit.")]
    Shape(serde_json::Error),
    /// GitHub answered, and what it said stops nit here: why, in nit's words.
    #[error("{0}")]
    Refused(String),
}

/// No answer at all: status 500, as octokit has it.
#[expect(
    clippy::needless_pass_by_value,
    reason = "a map_err adaptor: it takes the error it stands in for"
)]
fn unreachable(e: reqwest::Error) -> ApiError {
    ApiError::Http {
        status: 500,
        message: e.to_string(),
    }
}

/// An error status and its message.
fn failed(status: u16, body: &str) -> ApiError {
    ApiError::Http {
        status,
        message: error_message(body),
    }
}

/// An error response's message, as octokit's `toErrorMessage` builds it.
pub(super) fn error_message(body: &str) -> String {
    let Ok(data) = serde_json::from_str::<Value>(body) else {
        return body.to_owned();
    };
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let Some(message) = data.get("message") else {
        return format!("Unknown error: {data}");
    };
    let suffix = data
        .get("documentation_url")
        .map_or_default(|u| format!(" - {}", text(u)));
    match data.get("errors").and_then(Value::as_array) {
        Some(errors) => {
            let errors: Vec<String> = errors.iter().map(Value::to_string).collect();
            format!("{}: {}{suffix}", text(message), errors.join(", "))
        }
        None => format!("{}{suffix}", text(message)),
    }
}

/// A GraphQL response's data, or its errors as one message, in GitHub's own words.
/// With `partial`, data that came with errors is kept when it still reads as `T`: GitHub gives
/// the fields it couldn't (checks, to a token without Checks access) as null beside the rest.
pub(super) fn graphql_data<T: DeserializeOwned>(
    mut response: Value,
    partial: bool,
) -> Result<T, ApiError> {
    let data = response.get_mut("data").map_or_default(Value::take);
    if let Some(errors) = response.get("errors").and_then(Value::as_array) {
        if let Some(kept) = (partial && !data.is_null())
            .then(|| serde_json::from_value(data).ok())
            .flatten()
        {
            return Ok(kept);
        }
        // One refusal is repeated for each thing it refuses.
        let mut said: Vec<&str> = errors
            .iter()
            .map(|e| e["message"].as_str().unwrap_or_default())
            .collect();
        said.dedup();
        return Err(ApiError::Graphql(said.join("; ")));
    }
    serde_json::from_value(data).map_err(ApiError::Shape)
}

/// One poll's answer: the body when it changed (`None` on a 304 or when rate limited), its `ETag`,
/// and how long GitHub asks nit to wait before the next one.
pub(crate) struct Polled {
    pub body: Option<Value>,
    pub etag: Option<String>,
    pub wait: Option<Duration>,
    /// Rate limited (a secondary limit, or none left): back off by `wait`.
    pub limited: bool,
}

/// How long GitHub gets to answer one call before it counts as failed.
pub(super) const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// GitHub's API for one host and token.
pub(crate) struct Api {
    http: reqwest::Client,
    token: String,
    rest: String,
    graphql: String,
}

/// The GitHub the browser tests (e2e/) give a debug nit, in place of every host's. A release build
/// never reads it. The GitHub plugin is pointed at it too, so both ask the same server.
#[must_use]
pub fn test_server() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(at) = std::env::var("NIT_TEST_GITHUB") {
        return Some(at);
    }
    None
}

/// The REST base and the GraphQL address of `host`'s API: github.com's, or a GitHub Enterprise
/// server's own.
fn endpoints(host: &str) -> (String, String) {
    if let Some(at) = test_server() {
        return (at.clone(), format!("{at}/graphql"));
    }
    if host == "github.com" {
        (
            "https://api.github.com".to_owned(),
            "https://api.github.com/graphql".to_owned(),
        )
    } else {
        (
            format!("https://{host}/api/v3"),
            format!("https://{host}/api/graphql"),
        )
    }
}

impl Api {
    /// Where `remote`'s commits are fetched from with this sign-in.
    pub(crate) fn origin(&self, remote: &Remote) -> Origin {
        Origin::on_github(remote, &self.token)
    }

    /// github.com, or a GitHub Enterprise server's own address.
    pub(crate) fn new(host: &str, token: &str) -> Self {
        let (rest, graphql) = endpoints(host);
        Self::at(&rest, &graphql, token)
    }

    pub(crate) fn at(rest: &str, graphql: &str, token: &str) -> Self {
        Self::within(rest, graphql, token, ANSWER_WITHIN)
    }

    /// The API at these addresses, each call given `wait` to answer. A call with no end (a
    /// connection that went quiet while the laptop slept) would hold whoever waits on it, and
    /// everyone waiting behind them, for good.
    pub(super) fn within(rest: &str, graphql: &str, token: &str, wait: Duration) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(wait.min(Duration::from_secs(10)))
            .timeout(wait)
            .build()
            .unwrap_or_default();
        Self {
            http,
            token: token.to_owned(),
            rest: rest.to_owned(),
            graphql: graphql.to_owned(),
        }
    }

    /// A call to `url`, signed in and asking for GitHub's v3 answers.
    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "nit")
            .header(ACCEPT, "application/vnd.github.v3+json")
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value, ApiError> {
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(unreachable)?;
        if !(200..300).contains(&status) {
            return Err(failed(status, &body));
        }
        serde_json::from_str(&body).map_err(ApiError::Shape)
    }

    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        let url = format!("{}{path}", self.rest);
        let value = self
            .send(self.request(reqwest::Method::GET, &url).query(query))
            .await?;
        serde_json::from_value(value).map_err(ApiError::Shape)
    }

    /// A conditional GET for polling: with the `ETag` of the last answer, an unchanged resource is a
    /// 304 (free against GitHub's rate limit). Rate limiting is an answer too: it says how long to
    /// wait instead of failing.
    pub(crate) async fn poll(&self, path: &str, etag: Option<&str>) -> Result<Polled, ApiError> {
        let url = format!("{}{path}", self.rest);
        let mut request = self.request(reqwest::Method::GET, &url);
        if let Some(etag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let number = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        let reset_in = (number("x-ratelimit-remaining") == Some(0))
            .then(|| number("x-ratelimit-reset"))
            .flatten()
            .map(|reset| reset.saturating_sub(types::now_secs()));
        let wait = number("retry-after")
            .or(reset_in)
            .or_else(|| number("x-poll-interval"))
            .map(Duration::from_secs);
        let etag = headers
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if status == 304 {
            return Ok(Polled {
                body: None,
                etag,
                wait,
                limited: false,
            });
        }
        let limited = matches!(status, 403 | 429) && wait.is_some();
        if limited {
            return Ok(Polled {
                body: None,
                etag: None,
                wait,
                limited,
            });
        }
        let text = response.text().await.map_err(unreachable)?;
        if !(200..300).contains(&status) {
            return Err(failed(status, &text));
        }
        let body = serde_json::from_str(&text).map_err(ApiError::Shape)?;
        Ok(Polled {
            body: Some(body),
            etag,
            wait,
            limited,
        })
    }

    /// Any error fails it. For every mutation (one that errored did not happen, whatever data
    /// came with it) and every query a write is decided on: a field missing there would make a
    /// wrong write, as a pending review that can't be read would start a second one.
    pub(super) async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<T, ApiError> {
        self.graphql_with(query, variables, false).await
    }

    /// Keeps data that came with errors, when it still reads as `T`. Only for what is shown and
    /// never written from, where a field GitHub couldn't give is shown missing.
    pub(super) async fn graphql_partial<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<T, ApiError> {
        self.graphql_with(query, variables, true).await
    }

    async fn graphql_with<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        partial: bool,
    ) -> Result<T, ApiError> {
        let body = json!({ "query": query, "variables": variables });
        let request = self.request(reqwest::Method::POST, &self.graphql);
        let response = self.send(request.json(&body)).await?;
        graphql_data(response, partial)
    }
}

/// What gh may see of nit's environment: only what a command-line tool needs to run as you.
/// gh reads `GH_TOKEN`, `GITHUB_TOKEN` and `GH_CONFIG_DIR` ahead of its own
/// login, and those must not decide which token nit uses.
pub(super) fn kept(name: &str) -> bool {
    const KEEP: [&str; 22] = [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TMPDIR",
        "TERM",
        "COLORTERM",
        "LANG",
        "TZ",
        "SSH_AUTH_SOCK",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        // A corporate network needs these to reach GitHub at all.
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
    ];
    KEEP.contains(&name) || name.starts_with("LC_")
}

/// Where a GitHub token comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum TokenSource {
    /// Saved in nit.
    Nit,
    /// The GitHub CLI's own.
    Gh,
}

/// Your GitHub token and where it comes from: the one saved in nit, else the GitHub CLI's own.
pub(super) async fn sign_in(host: &str) -> Option<(String, TokenSource)> {
    if let Some(saved) = keychain::get(&keychain::github_token_name(host)).filter(|t| !t.is_empty())
    {
        return Some((saved, TokenSource::Nit));
    }
    let out = tokio::process::Command::new("gh")
        .args(["auth", "token", "--hostname", host])
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(kept)))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!token.is_empty()).then_some((token, TokenSource::Gh))
}

/// The token to call GitHub with, or `None` when you aren't signed in.
pub(crate) async fn token(host: &str) -> Option<String> {
    sign_in(host).await.map(|(token, _)| token)
}

/// The token to call GitHub with, read without waiting on a future: for a plugin's options.
#[must_use]
pub fn token_now(host: &str) -> Option<String> {
    if let Some(saved) = keychain::get(&keychain::github_token_name(host)).filter(|t| !t.is_empty())
    {
        return Some(saved);
    }
    let out = std::process::Command::new("gh")
        .args(["auth", "token", "--hostname", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!token.is_empty()).then_some(token)
}

/// Who a token signs in as, and where it came from.
pub(super) struct Account {
    pub host: String,
    pub login: Option<String>,
    /// Where the token came from, when there is one.
    pub source: Option<TokenSource>,
}

#[derive(Deserialize)]
pub(super) struct Login {
    pub login: String,
}

pub(super) async fn probe(host: &str) -> Account {
    let Some((token, source)) = sign_in(host).await else {
        return Account {
            host: host.to_owned(),
            login: None,
            source: None,
        };
    };
    let login = Api::new(host, &token)
        .get::<Login>("/user", &[])
        .await
        .ok()
        .map(|u| u.login);
    Account {
        host: host.to_owned(),
        login,
        source: Some(source),
    }
}

/// # Errors
/// When the keychain refuses.
pub fn save_token(host: &str, token: Option<&str>) -> Result<(), nit_app::keychain::KeychainError> {
    nit_app::keychain::set(&nit_app::keychain::github_token_name(host), token)?;
    SIGN_INS.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// One more for every token saved: every review signs in again with it, whichever page saved it.
pub(super) static SIGN_INS: AtomicU64 = AtomicU64::new(0);

/// How a reason starts when no sign-in was found.
pub(super) const NOT_SIGNED_IN: &str = "Not signed in to GitHub.";
