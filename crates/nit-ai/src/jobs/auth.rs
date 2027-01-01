//! Whether Claude Code and Codex are signed in, as their own commands say.

use nit_agents::transport::child_env;
use serde_json::Value;

use nit_app::conf::page::AccountUse;
use nit_app::conf::settings::AccountAgent;
use nit_app::keychain;
use nit_app::types::AuthStatus;
use std::process::Stdio;
use std::time::Duration;

/// How long a login waits for you to finish it in the browser.
const SIGN_IN_WAIT: Duration = Duration::from_secs(600);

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

/// Whether Claude can run, as `claude auth status` says. `home` is the account's login folder, else the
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

/// Whether the account's own login folder is signed in, and as whom.
pub async fn account_status(account: &AccountUse) -> AuthStatus {
    let home = Some(account.folder.as_str()).filter(|f| !f.is_empty());
    match account.agent {
        AccountAgent::Claude => claude_status(home).await,
        AccountAgent::Codex => codex_status(home).await,
        // Nothing to install or sign in: it has its key, or it doesn't.
        AccountAgent::Nit => {
            let has_key = keychain::get(&keychain::account_key(&account.name)).is_some();
            AuthStatus {
                installed: true,
                logged_in: has_key,
                method: None,
                account: None,
                has_key,
            }
        }
    }
}

/// Signs the account's login folder in with the agent's own login, which opens the browser on the
/// machine nit runs on and ends when you have finished there. nit never sees what it saves.
/// Dropped, it stops the login.
///
/// # Errors
/// Why it isn't signed in.
pub async fn sign_in(account: &AccountUse) -> Result<AuthStatus, String> {
    if account.agent == AccountAgent::Nit {
        return Err("An API key has no login.".into());
    }
    let folder = std::path::Path::new(&account.folder);
    nit_app::store::make_private(folder)
        .map_err(|e| format!("{} can't be made: {e}", account.folder))?;
    let (program, args, key) = match account.agent {
        AccountAgent::Claude => ("claude", ["auth", "login"].as_slice(), "CLAUDE_CONFIG_DIR"),
        AccountAgent::Codex | AccountAgent::Nit => {
            // Else Codex can keep this login in the system keychain, where every folder shares it.
            let config = folder.join("config.toml");
            if !config.exists() {
                std::fs::write(&config, "cli_auth_credentials_store = \"file\"\n")
                    .map_err(|e| format!("{} can't be written: {e}", config.display()))?;
            }
            ("codex", ["login"].as_slice(), "CODEX_HOME")
        }
    };
    let mut login = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(child_env())
        .env(key, &account.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| format!("`{program}` isn't installed, or isn't on your PATH."))?;
    // Held open: Claude Code reads a pasted code from it, and its end would be taken as an answer.
    let _stdin = login.stdin.take();
    tokio::time::timeout(SIGN_IN_WAIT, login.wait())
        .await
        .map_err(|_| "Nobody finished signing in within ten minutes.".to_owned())?
        .map_err(|e| format!("`{program}` stopped: {e}"))?;
    let status = account_status(account).await;
    if status.logged_in {
        Ok(status)
    } else {
        Err(format!(
            "`{program} {}` ended without signing you in.",
            args.join(" ")
        ))
    }
}

/// Signs the account's login folder out, before nit deletes it.
pub async fn sign_out(account: &AccountUse) {
    let (program, args, key) = match account.agent {
        AccountAgent::Claude => ("claude", ["auth", "logout"].as_slice(), "CLAUDE_CONFIG_DIR"),
        AccountAgent::Codex => ("codex", ["logout"].as_slice(), "CODEX_HOME"),
        AccountAgent::Nit => return,
    };
    // An agent no longer installed can't be asked: its folder goes all the same.
    let _ = run(program, args, Some((key, &account.folder))).await;
}
