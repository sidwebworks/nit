//! Run one turn against a real agent and print its events.
//!
//! ```text
//! cargo run --example agent -- <claude|codex> <dir> <prompt> [--edit] [--schema <json>] [--resume <id>] [--interrupt] [--model <id>] [--effort <low|medium|high>] [--allow] [--tools <url> <token> <name,...>] [--key <api key>]
//! ```
//!
//! Requests are answered the way nit's jobs layer will: anything naming a path outside `dir`, or
//! a command asking to leave the sandbox, is rejected. `--interrupt` stops the turn at its first
//! streamed text, then interrupts again once it is idle. `--allow` answers every request
//! `Always` instead.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use nit_agents::{
    Access, AgentDriver, AgentEvent, Credential, Decision, Effort, Request, SessionConfig,
    ToolServer, Turn,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: agent <claude|codex> <dir> <prompt> [--edit] [--schema <json>] [--resume <id>] [--interrupt] [--model <id>] [--effort <low|medium|high>] [--allow] [--tools <url> <token> <name,...>] [--key <api key>]";
    let (Some(id), Some(dir), Some(prompt)) = (args.next(), args.next(), args.next()) else {
        return Err(usage.into());
    };
    let cwd = std::fs::canonicalize(dir)?;
    let (mut access, mut output, mut resume, mut interrupt) = (Access::ReadOnly, None, None, false);
    let (mut model, mut effort, mut allow) = (None, None, false);
    let (mut tools, mut credential) = (None, Credential::External);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--edit" => access = Access::Edit,
            "--tools" => {
                let (Some(url), Some(token), Some(names)) = (args.next(), args.next(), args.next())
                else {
                    return Err(usage.into());
                };
                let names = names.split(',').map(str::to_owned).collect();
                tools = Some(ToolServer { url, token, names });
            }
            "--key" => credential = Credential::Key(args.next().ok_or(usage)?),
            "--schema" => output = Some(serde_json::from_str(&args.next().ok_or(usage)?)?),
            "--resume" => resume = Some(args.next().ok_or(usage)?),
            "--interrupt" => interrupt = true,
            "--model" => model = Some(args.next().ok_or(usage)?),
            "--effort" => {
                effort = Some(match args.next().as_deref() {
                    Some("low") => Effort::Low,
                    Some("medium") => Effort::Medium,
                    Some("high") => Effort::High,
                    _ => return Err(usage.into()),
                });
            }
            "--allow" => allow = true,
            _ => return Err(usage.into()),
        }
    }
    let drivers: Vec<Box<dyn AgentDriver>> = vec![
        Box::new(nit_agents::claude::ClaudeDriver::new()),
        Box::new(nit_agents::codex::CodexDriver::new()),
    ];
    let driver = drivers
        .into_iter()
        .find(|d| d.id() == id)
        .ok_or("no such agent")?;
    println!("probe: {}", serde_json::to_string(&driver.probe().await)?);

    let config = SessionConfig {
        cwd: cwd.clone(),
        access,
        instructions: "Be brief.".into(),
        tools,
        model,
        effort,
        credential,
        config_dir: None,
        resume,
        output,
        unreadable: Vec::new(),
    };
    let mut session = driver.open(config).await?;
    session.prompt(Turn { text: prompt }).await?;
    let mut interrupted = false;
    while let Some(event) = session.events().recv().await {
        println!("{}", serde_json::to_string(&event)?);
        match event {
            AgentEvent::Request(request) => {
                let decision = if allow {
                    Decision::Always
                } else {
                    decide(&request, &cwd)
                };
                println!("respond: {} {decision:?}", request.id);
                session.respond(request.id, decision).await?;
            }
            AgentEvent::Delta { .. } if interrupt && !interrupted => {
                interrupted = true;
                println!("interrupt while running: {}", session.interrupt().await?);
            }
            AgentEvent::Done(_) => break,
            _ => {}
        }
    }
    if interrupt {
        println!("interrupt while idle: {}", session.interrupt().await?);
    }
    println!("native_id: {}", session.native_id().unwrap_or("none"));
    Ok(())
}

/// nit's confinement: every path must be inside `cwd`, and a request that names none (a command
/// asking to run outside the sandbox) is rejected.
fn decide(request: &Request, cwd: &Path) -> Decision {
    let inside = |path: &String| {
        let path = PathBuf::from(path);
        let path = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        // A file not written yet has no canonical path; its directory does.
        let resolved = path
            .parent()
            .and_then(|dir| std::fs::canonicalize(dir).ok());
        resolved.is_some_and(|dir| dir.starts_with(cwd))
    };
    if !request.resources.is_empty() && request.resources.iter().all(inside) {
        Decision::Once
    } else {
        Decision::Reject
    }
}
