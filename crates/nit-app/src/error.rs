//! A failure explained for a person, the same in the terminal, over the daemon's socket and on
//! the page.

use crate::REPO;

/// A failure explained for a person: what happened, why, and what to do. It crosses the daemon's
/// socket as itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[error("{title}")]
pub struct NitError {
    pub title: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

impl NitError {
    #[must_use]
    pub fn new(title: impl Into<String>, detail: Option<String>, hint: Option<String>) -> Self {
        Self {
            title: title.into(),
            detail,
            hint,
        }
    }

    /// `e` as it was explained, or else in its own words as the title. Unlike `explain`, which
    /// the terminal uses, an error nobody explained isn't called a bug here: the other end decides
    /// that.
    #[must_use]
    pub fn of(e: &anyhow::Error) -> Self {
        e.downcast_ref::<Self>()
            .cloned()
            .unwrap_or_else(|| Self::new(e.to_string(), None, None))
    }

    /// The failure in one line, for a page. A long detail (a checksum, say) stays in the log.
    #[must_use]
    pub fn one_line(&self) -> String {
        let mut line = String::new();
        for part in [
            Some(self.title.as_str()),
            self.detail.as_deref().filter(|d| d.len() <= 100),
            self.hint.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !line.is_empty() {
                line.push_str(". ");
            }
            line.push_str(part);
        }
        line.replace("..", ".")
    }
}

/// A failure a command returns, explained: what went wrong, the detail when there is one, and
/// what to do about it.
#[must_use]
pub fn explained(
    title: impl Into<String>,
    detail: Option<String>,
    hint: impl Into<String>,
) -> anyhow::Error {
    NitError::new(title, detail, Some(hint.into())).into()
}

/// Any error as a `NitError`: GitHub's (401, 403, 404, rate limits) and the network's get plain
/// words and a next step; anything else is a bug in nit, and says where to report it.
pub(crate) fn explain(e: &anyhow::Error) -> NitError {
    if let Some(err) = e.downcast_ref::<NitError>() {
        return err.clone();
    }
    let message = e.to_string();
    let reach = || {
        NitError::new(
            "Couldn't reach GitHub",
            Some(message.clone()),
            Some("Check your connection, then try again.".into()),
        )
    };
    if let Some(err) = e.downcast_ref::<reqwest::Error>() {
        match err.status().map(|s| s.as_u16()) {
            Some(401) => {
                return NitError::new(
                    "GitHub didn't accept your sign-in",
                    Some("The token nit used is missing, expired or revoked.".into()),
                    Some("Run `gh auth login`, or save a token in nit's Settings → GitHub.".into()),
                )
            }
            Some(403 | 429) => {
                let hint = if message.to_lowercase().contains("rate limit") {
                    "Wait a few minutes and try again."
                } else {
                    "Check the token can read this repository."
                };
                return NitError::new(
                    "GitHub refused the request",
                    message.split(" - ").next().map(str::to_owned),
                    Some(hint.into()),
                );
            }
            Some(404) => {
                return NitError::new(
                    "GitHub couldn't find that",
                    Some("It doesn't exist, or the token can't see it.".into()),
                    Some("Check the repository and number, and that you're signed in to the right account.".into()),
                )
            }
            _ if err.is_connect() || err.is_timeout() => return reach(),
            _ => {}
        }
    }
    if let Some(err) = e.downcast_ref::<std::io::Error>() {
        use std::io::ErrorKind::{ConnectionRefused, ConnectionReset, TimedOut};
        if matches!(err.kind(), ConnectionRefused | ConnectionReset | TimedOut) {
            return reach();
        }
    }
    let lower = message.to_lowercase();
    if lower.contains("fetch failed") || lower.contains("unable to connect") {
        return reach();
    }
    NitError::new(
        message,
        Some("This looks like a bug in nit.".into()),
        Some(format!(
            "Run with NIT_DEBUG=1 for details, and report it at https://github.com/{REPO}/issues"
        )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nit_error_is_kept_and_anything_else_is_a_bug() {
        let e: anyhow::Error = NitError::new("t", Some("why".into()), None).into();
        assert_eq!(explain(&e), NitError::new("t", Some("why".into()), None));
        let bug = explain(&anyhow::anyhow!("boom"));
        assert_eq!(bug.title, "boom");
        assert_eq!(bug.detail.as_deref(), Some("This looks like a bug in nit."));
        assert!(bug
            .hint
            .unwrap()
            .ends_with("https://github.com/sidwebworks/nit/issues"));
        let io: anyhow::Error = std::io::Error::from(std::io::ErrorKind::ConnectionRefused).into();
        assert_eq!(explain(&io).title, "Couldn't reach GitHub");
    }

    #[test]
    fn one_line_leaves_a_long_detail_out() {
        let short = NitError::new(
            "Homebrew couldn't upgrade nit",
            Some("no such tap".into()),
            Some("Try it yourself: brew upgrade sidwebworks/tap/nit".into()),
        );
        assert_eq!(
            short.one_line(),
            "Homebrew couldn't upgrade nit. no such tap. Try it yourself: brew upgrade sidwebworks/tap/nit"
        );
        let long = NitError::new(
            "The download didn't match its checksum",
            Some("x".repeat(140)),
            Some("Try again.".into()),
        );
        assert_eq!(
            long.one_line(),
            "The download didn't match its checksum. Try again."
        );
    }
}
