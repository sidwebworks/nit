//! nit: keyboard-first local code review. One binary: the CLI, the server and the page.

mod app;
mod cli;
mod commands;
mod daemon;
mod desktop;
mod link;
mod login_service;
mod memory;
#[cfg(target_os = "macos")]
mod menubar;
mod notes;
mod opener;
mod resume;
mod server;
mod this_nit;
#[cfg(test)]
mod typescript;

use nit_app::term;
use this_nit::VERSION;

/// nit for `x86_64` is built for CPUs with AVX2 (`.cargo/config.toml`). On an older one it would
/// stop on the first such instruction with no word of why, so it is said here, first.
#[cfg(target_arch = "x86_64")]
fn needs_avx2() {
    if !std::arch::is_x86_feature_detected!("avx2") {
        eprintln!("nit needs a CPU with AVX2 (Intel from 2013, AMD from 2015). This one has none.");
        std::process::exit(1);
    }
}

fn main() {
    // First, while nit has one thread: nothing nit starts gets the terminal's resume token.
    resume::take_token();
    #[cfg(target_arch = "x86_64")]
    needs_avx2();
    // nit's app, started by macOS for a click on one of its notifications: no arguments, and
    // nothing to review where it was started.
    #[cfg(target_os = "macos")]
    if std::env::args().len() == 1
        && std::env::current_exe().is_ok_and(|exe| desktop::mac::inside_bundle(&exe))
    {
        menubar::respond();
    }
    let asked = match cli::parse(std::env::args().skip(1)) {
        Ok(asked) => asked,
        Err(e) => term::fail(&e.into()),
    };
    // The menu bar icon is AppKit's, which runs on the main thread and needs no runtime.
    #[cfg(target_os = "macos")]
    if let cli::Cli::MenuBar { icon } = asked {
        menubar::run(icon);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_name("nit")
        .max_blocking_threads(64)
        .thread_keep_alive(std::time::Duration::from_secs(30))
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => term::fail(&e.into()),
    };
    let done = runtime.block_on(run(asked));
    // Not waited for longer: a thread stuck in the system (a file watch that never started) would
    // keep a nit that stopped alive for good.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    if let Err(e) = done {
        term::fail(&e);
    }
}

async fn run(asked: cli::Cli) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    // An agent or an editor starts these two and talks to them on stdin. Typed by hand there
    // is no one talking, and nothing would ever be printed: say what the command is for.
    let typed = std::io::stdin().is_terminal();
    let asked = match asked {
        cli::Cli::Mcp { .. } if typed => cli::Cli::Help(Some("mcp")),
        cli::Cli::Acp { .. } if typed => cli::Cli::Help(Some("acp")),
        asked => asked,
    };
    let (target, attach, debug) = match asked {
        cli::Cli::Help(command) => {
            println!("{}", app::help::text(VERSION, command));
            return Ok(());
        }
        cli::Cli::Version => {
            println!("{VERSION}");
            return Ok(());
        }
        cli::Cli::Completions(shell) => {
            cli::completions(shell);
            return Ok(());
        }
        // Run as an administrator: before anything of nit's own is read or made.
        cli::Cli::Hosts { remove } => return app::hosts::run(remove),
        // nit looking after itself works from anywhere, not just a repository.
        cli::Cli::Status => return commands::status::run().await,
        cli::Cli::Plugin(action) => return commands::plugins::run(action),
        cli::Cli::Update => return commands::update::run().await,
        cli::Cli::Uninstall { purge, yes } => return commands::uninstall::run(purge, yes).await,
        cli::Cli::Stop => return commands::open::stop().await,
        cli::Cli::License(action) => return commands::license::run(action).await,
        cli::Cli::Logs { follow } => return commands::open::logs(follow).await,
        cli::Cli::Mcp { repo } => return commands::mcp::mcp(repo).await,
        cli::Cli::McpAdd { app, print } => return commands::mcp_setup::add(&app, print),
        cli::Cli::McpSkill { print } => return commands::mcp_setup::skill(print),
        cli::Cli::Acp { codex } => {
            // The agent's own CLI behind ACP, on this terminal's stdin and stdout.
            let driver: Box<dyn nit_agents::AgentDriver> = if codex {
                Box::new(nit_agents::codex::CodexDriver::new())
            } else {
                Box::new(nit_agents::claude::ClaudeDriver::new())
            };
            let input = tokio::io::BufReader::new(tokio::io::stdin());
            nit_agents::acp_agent::serve(driver.as_ref(), input, tokio::io::stdout()).await?;
            return Ok(());
        }
        cli::Cli::Notices => {
            // The notices travel beside the binary, not in it: a megabyte nit never reads.
            println!(
                "\n  nit is free software under the GNU AGPL, version 3. Its source:\n  {}\n\n  It includes third-party software, each under its own licence.\n  Their notices are THIRD-PARTY-NOTICES.txt, beside nit in every release archive:\n  {}\n",
                term::color::dim(&format!("https://github.com/{}", nit_app::REPO)),
                term::color::dim(&format!(
                    "https://github.com/{}/releases/tag/v{VERSION}",
                    nit_app::REPO
                ))
            );
            return Ok(());
        }
        cli::Cli::Service { install: true } => return login_service::install().await,
        cli::Cli::Service { install: false } => return login_service::uninstall().await,
        cli::Cli::Daemon { service, takeover } => return daemon::run(service, takeover).await,
        cli::Cli::OpenLink(link) => return desktop::linux::open(&link).await,
        // Run from `main`, before there was a runtime.
        #[cfg(target_os = "macos")]
        cli::Cli::MenuBar { .. } => return Ok(()),
        cli::Cli::Review {
            target,
            attach,
            debug,
        } => (target, attach, debug),
    };
    term::header(VERSION);
    commands::open::review(target, attach, debug).await
}
