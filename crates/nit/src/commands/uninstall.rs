//! `nit uninstall`: removes nit, its app or desktop entry and its login service, and with
//! `--purge` your reviews, settings and keys.

use std::io::Write;
use std::path::Path;

use super::{interactive, mb, say, size};
use crate::app::hosts;
use crate::app::release::{install, Install, Kind};
use crate::this_nit::VERSION;
use nit_app::conf::file::ConfigFile;
use nit_app::conf::page::{own_account_folder, AccountUse};
use nit_app::error::explained;
use nit_app::keychain;
use nit_app::store::data_dir;
use nit_app::term::{self, color as c};

/// `message [y/N] `, then true for y.
fn confirm(message: &str) -> bool {
    let mut stdout = std::io::stdout();
    let _ = write!(stdout, "{message} [y/N] ");
    let _ = stdout.flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && matches!(answer.trim(), "y" | "Y")
}

/// The list `nit uninstall` shows before it asks.
fn say_what_goes(i: &Install, previous: Option<&Path>, purge: bool, data: &Path, config: &Path) {
    let minus = c::red("−");
    say(&format!("  {}", c::bold("This removes")));
    say(&format!(
        "    {minus} {}",
        if i.kind == Kind::Brew {
            "the Homebrew package nit".into()
        } else {
            term::tilde(&i.path)
        }
    ));
    if let Some(previous) = previous {
        say(&format!(
            "    {minus} {} {}",
            term::tilde(previous),
            c::dim("the nit before this one")
        ));
    }
    if crate::desktop::installed() {
        say(&format!("    {minus} {}", crate::desktop::WHAT));
    }
    if purge {
        if data.exists() {
            let what = c::dim(&format!(
                "your reviews, drafts and settings · {}",
                mb(size(data))
            ));
            say(&format!("    {minus} {} {what}", term::tilde(data)));
        }
        if config.exists() {
            say(&format!(
                "    {minus} {} {}",
                term::tilde(config),
                c::dim("your config")
            ));
        }
        say(&format!(
            "    {minus} nit's keys in your keychain {}",
            c::dim("API keys and GitHub tokens")
        ));
    } else {
        say(&format!(
            "  {}",
            c::dim(&format!(
                "Your reviews and settings stay in {}; --purge removes them too.",
                term::tilde(data)
            ))
        ));
    }
}

/// `nit uninstall`: removes nit after saying what goes and asking (unless `yes`); `purge` takes
/// your reviews, settings and keys too.
///
/// # Errors
/// With an explained failure.
pub async fn run(purge: bool, yes: bool) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    term::header(VERSION);
    let i = install();
    if i.kind == Kind::Source {
        return Err(explained(
            "This nit runs from source",
            Some("There's no installed release to remove.".into()),
            "Delete the checkout to remove it.",
        ));
    }

    let data = data_dir();
    let cfg = nit_app::conf::file::user_config_path();
    let config = cfg.parent().unwrap_or(&cfg);
    // What `mise run install:local` keeps beside the nit it replaced.
    let previous = i.path.with_extension("previous");
    let previous = (i.kind == Kind::Binary && previous.is_file()).then_some(previous);
    say_what_goes(&i, previous.as_deref(), purge, &data, config);
    say("");

    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(explained(
                "nit asks before removing itself",
                None,
                "Run it in a terminal, or pass --yes.",
            ));
        }
        if !confirm(&format!("  {}", c::bold("Remove?"))) {
            say(&format!("  {}\n", c::dim("Nothing removed.")));
            return Ok(());
        }
    }

    // No server, agent or language server of nit's is left behind, and nothing starts it again.
    crate::link::stop_and_wait().await;
    let _ = crate::login_service::remove_now().await;
    crate::desktop::remove();
    if i.kind == Kind::Brew {
        if !interactive("brew", &["uninstall", "nit"]).await {
            return Err(explained(
                "Homebrew couldn't remove nit",
                None,
                "Try: brew uninstall nit",
            ));
        }
    } else if let Err(e) = std::fs::remove_file(&i.path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.into());
        }
    }
    if let Some(previous) = &previous {
        let _ = std::fs::remove_file(previous);
    }
    say(&format!("  {} Removed nit", c::green("✓")));
    hosts::forget();

    if purge {
        // An agent can keep the login of a folder nit made outside it, in the system's keychain.
        for (name, account) in &ConfigFile::shared().get().config.accounts {
            let account = AccountUse::of(name, account);
            if Path::new(&account.folder) == own_account_folder(name) {
                nit_ai::jobs::sign_out(&account).await;
            }
        }
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_dir_all(config);
        keychain::purge();
        say(&format!(
            "  {} Removed your reviews, settings, config and keys",
            c::green("✓")
        ));
    }
    say(&format!("\n  {}\n", c::dim("Thanks for trying nit.")));
    Ok(())
}
