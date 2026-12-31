//! `nit status`: which nit this is and how it was installed, where its data is, what runs AI,
//! the GitHub account, and the server with its open reviews.

use super::{ago, dot, mb, row, say, size};
use crate::app::hosts;
use crate::app::release::{self, Kind};
use crate::this_nit::VERSION;
use nit_app::store::data_dir;
use nit_app::term::{self, color as c};
use nit_app::types::{AiWay, AuthStatus};
use nit_repo::github::api::TokenSource;

fn ai(name: &str, s: &AuthStatus) -> String {
    if !s.installed {
        format!("{} {name} {}", dot("dim"), c::dim("not installed"))
    } else if s.logged_in {
        let method = s.method.as_deref().map_or(String::new(), |m| {
            c::dim(&format!(
                " · {}",
                if m == "claude.ai" {
                    "Claude subscription"
                } else {
                    m
                }
            ))
        });
        format!("{} {name}{method}", dot("green"))
    } else if s.has_key {
        format!("{} {name} {}", dot("green"), c::dim("· API key"))
    } else {
        format!("{} {name} {}", dot("yellow"), c::dim("not signed in"))
    }
}

/// What runs AI now and why, in one line, as the one place that decides it says.
async fn runs_ai() -> String {
    let d = nit_ai::jobs::decided().await;
    let Some(runs) = d.runs else {
        return format!("{} {}", dot("yellow"), c::dim(&d.why));
    };
    let name = match (runs, d.provider) {
        (AiWay::Nit, Some(provider)) => format!("API key · {provider}"),
        (AiWay::Nit, None) => "API key".into(),
        (AiWay::Claude, _) => "Claude Code".into(),
        (AiWay::Codex, _) => "Codex".into(),
        (AiWay::Acp, _) => "another agent".into(),
    };
    let why = c::dim(&format!("· {}", d.why));
    format!("{} runs with {name} {why}", dot("green"))
}

/// `nit status`: this nit, its data, AI, GitHub and the server.
///
/// # Errors
/// With an explained failure.
#[allow(clippy::too_many_lines, reason = "one report, row by row")]
pub async fn run() -> anyhow::Result<()> {
    term::header(VERSION);
    let i = release::install();
    let source = i.kind == Kind::Source;
    let (update, claude, codex, gh) = term::task(
        "Checking",
        async {
            tokio::join!(
                async {
                    if source {
                        None
                    } else {
                        release::latest(0).await
                    }
                },
                nit_ai::jobs::claude_status(None),
                nit_ai::jobs::codex_status(None),
                nit_repo::github::read::account("github.com"),
            )
        },
        |_| "Checked".into(),
    )
    .await;
    say("");

    match &update {
        _ if source => row(
            "Version",
            &format!("{VERSION} {}", c::dim("from source")),
            "",
        ),
        None => row(
            "Version",
            VERSION,
            "couldn't reach GitHub to check for updates",
        ),
        Some(u) if release::newer(&u.version, VERSION) => row(
            "Version",
            &format!(
                "{VERSION} {}",
                c::yellow(&format!("→ {} is out", u.version))
            ),
            "run nit update",
        ),
        Some(_) => row("Version", &format!("{VERSION} {}", c::green("latest")), ""),
    }
    row("Installed", &term::tilde(&i.path), i.kind.said());
    let data = data_dir();
    row(
        "Data",
        &term::tilde(&data),
        &if data.exists() {
            mb(size(&data))
        } else {
            "nothing yet".into()
        },
    );
    let cfg = nit_app::conf::file::user_config_path();
    row(
        "Config",
        &term::tilde(&cfg),
        if cfg.exists() { "" } else { "not created yet" },
    );
    say("");

    row("AI", &runs_ai().await, "");
    row("", &ai("Claude Code", &claude), "");
    row("", &ai("Codex", &codex), "");
    // Any other agent nit knows by name and finds here: Settings → AI can pick it.
    for agent in nit_agents::catalog::installed() {
        row(
            "",
            &format!("{} {}", dot("green"), agent.name),
            &agent.command().join(" "),
        );
    }
    let github = match (gh.login.as_deref(), gh.source) {
        (Some(login), source) => {
            format!(
                "{} {login} {}",
                dot("green"),
                c::dim(if source == Some(TokenSource::Nit) {
                    "· token"
                } else {
                    "· GitHub CLI"
                })
            )
        }
        (None, Some(_)) => format!("{} {}", dot("red"), c::red("sign-in refused")),
        (None, None) => format!(
            "{} not signed in {}",
            dot("yellow"),
            c::dim("· gh auth login")
        ),
    };
    row("GitHub", &github, "");
    say("");

    if hosts::host() != hosts::NAME {
        row(
            "Address",
            &format!("{} localhost", dot("yellow")),
            "this system doesn't know nit.localhost · sudo nit hosts",
        );
    }
    match crate::link::status().await {
        None => row("Server", &c::dim("not running"), "nit starts it"),
        Some(s) => {
            row(
                "Server",
                &format!("{} {}", dot("green"), crate::this_nit::address(s.port)),
                &format!(
                    "pid {}{}",
                    s.pid,
                    if s.service { " · login service" } else { "" }
                ),
            );
            if s.reviews.is_empty() {
                row("Reviews", &c::dim("none open"), "");
            }
            for (n, r) in s.reviews.iter().enumerate() {
                let folder = r.review.folder.file_name().unwrap_or_default();
                row(
                    if n == 0 { "Reviews" } else { "" },
                    &format!(
                        "{}  {} {}",
                        c::cyan(&r.url),
                        folder.to_string_lossy(),
                        c::dim(&r.review.branch)
                    ),
                    &ago(r.opened_at),
                );
            }
        }
    }
    say("");
    Ok(())
}
