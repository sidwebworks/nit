//! Whether Claude Code and Codex are signed in, as their own commands say.

use nit_agents::transport::child_env;
use serde_json::Value;

use nit_app::keychain;
use nit_app::types::AuthStatus;

/// `program args` in the environment the agent's runs get, with `home` as that agent's login
/// folder, so its answer is what they will see; `None` when it cannot be run (not installed).
pub(super) async fn run(
    program: &str,
    args: &[&str],
    home: Option<(&str, &str)>,
) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(child_env())
        .stdin(std::process::Stdio::null());
    if let Some((key, value)) = home {
        cmd.env(key, value);
    }
    cmd.output().await.ok()
}

/// Whether Claude can run. nit never signs you in itself: Claude Code's own login is yours to
/// manage, and nit only asks `claude auth status`. `home` is the account's login folder, else the
/// default.
pub async fn claude_status(home: Option<&str>) -> AuthStatus {
    let has_key = keychain::get(keychain::ANTHROPIC).is_some();
    let Some(out) = run(
        "claude",
        &["auth", "status", "--json"],
        home.map(|h| ("CLAUDE_CONFIG_DIR", h)),
    )
    .await
    else {
        return AuthStatus {
            installed: false,
            logged_in: false,
            method: None,
            account: None,
            has_key,
        };
    };
    let status: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    // Who, as `initialize` reports it (`account.email`); `auth status` keeps the same account table.
    let account = status["account"]["email"]
        .as_str()
        .or_else(|| status["email"].as_str())
        .map(str::to_owned);
    AuthStatus {
        installed: true,
        logged_in: status["loggedIn"] == true,
        method: status["authMethod"].as_str().map(str::to_owned),
        account,
        has_key,
    }
}

/// Whether Codex can run: installed, and signed in (`codex login status`) or given a key. `home`
/// is the account's login folder, else the default.
pub async fn codex_status(home: Option<&str>) -> AuthStatus {
    let has_key = keychain::get(keychain::OPENAI).is_some();
    let Some(out) = run(
        "codex",
        &["login", "status"],
        home.map(|h| ("CODEX_HOME", h)),
    )
    .await
    else {
        return AuthStatus {
            installed: false,
            logged_in: false,
            method: None,
            account: None,
            has_key,
        };
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    let logged_in = out.status.success() && !text.contains("not logged in");
    let method = if !logged_in {
        None
    } else if text.contains("chatgpt") {
        Some("ChatGPT".to_owned())
    } else if text.contains("api key") {
        Some("API key".to_owned())
    } else {
        None
    };
    AuthStatus {
        installed: true,
        logged_in,
        method,
        account: None,
        has_key,
    }
}
