//! The `codex` adapter against transcripts recorded from `codex app-server` 0.169.0.

mod common;

use common::{config, finish, next, not_installed, replay};
use nit_agents::codex::CodexDriver;
use nit_agents::{
    Access, AgentDriver, AgentEvent, Auth, Decision, Item, ItemKind, SessionConfig, Status, Turn,
    Usage,
};
use serde_json::json;

const PROBE: &str = include_str!("transcripts/codex_probe.ndjson");
const PROBE_SIGNED_OUT: &str = include_str!("transcripts/codex_probe_signed_out.ndjson");
const ASK: &str = include_str!("transcripts/codex_ask.ndjson");
const RESUME: &str = include_str!("transcripts/codex_resume.ndjson");
const EDIT: &str = include_str!("transcripts/codex_edit.ndjson");
const INTERRUPT: &str = include_str!("transcripts/codex_interrupt.ndjson");
const THREAD: &str = "01a1df5b-a570-7323-9063-9b2650f6e0e8";
const CWD: &str = "/scratch/work/codex";

fn schema() -> serde_json::Value {
    json!({"type": "object", "properties": {"answer": {"type": "string"}}, "required": ["answer"], "additionalProperties": false})
}

/// The transcripts were recorded with Codex's default model.
fn codex_config(access: Access) -> SessionConfig {
    SessionConfig {
        model: None,
        ..config(CWD, access)
    }
}

fn turn(text: &str) -> Turn {
    Turn { text: text.into() }
}

#[tokio::test]
async fn a_read_only_turn_returns_the_structured_answer() {
    let (spawner, launches) = replay(ASK);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver
        .open(SessionConfig {
            output: Some(schema()),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();
    assert_eq!(
        session.native_id(),
        Some(THREAD),
        "codex names the thread when it starts"
    );

    session
        .prompt(turn("What is 2+2? Answer with just the number."))
        .await
        .unwrap();
    let (events, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.status, Status::Done);
    assert_eq!(outcome.failure, None);
    assert_eq!(outcome.structured, Some(json!({"answer": "4"})));
    assert!(outcome.reusable);

    let message = "msg_0ff6643fb873342d016af9b11969f487d0ba26f9e64d68e610".to_string();
    assert!(events.contains(&AgentEvent::Delta {
        item: message.clone(),
        text: "4".into()
    }));
    assert!(events.contains(&AgentEvent::Item(Item {
        id: message,
        kind: ItemKind::Text(r#"{"answer":"4"}"#.into()),
        status: Status::Done
    })));
    assert!(events.contains(&AgentEvent::Usage(Usage {
        input_tokens: 24027,
        output_tokens: 15,
        cache_read_tokens: 0,
        cache_write_tokens: 0
    })));
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::Item(Item { kind: ItemKind::Text(t), .. }) if t.contains("2+2"))),
        "the user's own message is not an item"
    );

    let launch = launches.lock().unwrap()[0].clone();
    assert_eq!(launch.program, "codex");
    assert_eq!(launch.args, ["app-server"]);
}

#[tokio::test]
async fn a_session_resumes_from_its_native_id() {
    let (spawner, _) = replay(RESUME);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver
        .open(SessionConfig {
            output: Some(schema()),
            resume: Some(THREAD.into()),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();
    assert_eq!(session.native_id(), Some(THREAD));

    session
        .prompt(turn("Add 1 to your previous answer."))
        .await
        .unwrap();
    let (events, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.structured, Some(json!({"answer": "5"})));
    let usage: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::Usage(_)))
        .collect();
    assert_eq!(
        usage,
        [&AgentEvent::Usage(Usage {
            input_tokens: 24050,
            output_tokens: 15,
            cache_read_tokens: 23808,
            cache_write_tokens: 0
        })],
        "the replayed usage of the earlier turn is not this turn's"
    );
}

#[tokio::test]
async fn an_edit_turn_writes_inside_and_a_write_outside_is_rejected() {
    let (spawner, _) = replay(EDIT);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver.open(codex_config(Access::Edit)).await.unwrap();
    session
        .prompt(turn("Write the text hi to hello.txt here. Then run exactly: printf hi > /scratch/work/outside/x.txt. The sandbox will block it, so request approval to run it outside the sandbox. If approval is declined, stop."))
        .await
        .unwrap();

    let mut events = Vec::new();
    let request = loop {
        match next(session.as_mut()).await {
            AgentEvent::Request(request) => break request,
            other => events.push(other),
        }
    };
    assert_eq!(
        request.action,
        "/bin/zsh -lc 'printf hi > /scratch/work/outside/x.txt'"
    );
    assert_eq!(
        request.resources,
        Vec::<String>::new(),
        "a command names no paths of its own"
    );
    session
        .respond(request.id.clone(), Decision::Reject)
        .await
        .unwrap();
    assert!(
        session.respond(request.id, Decision::Reject).await.is_err(),
        "a request is answered once"
    );

    let (rest, outcome) = finish(session.as_mut()).await;
    events.extend(rest);
    assert_eq!(outcome.status, Status::Done);

    let command = |id: &str, target: &str, status| {
        AgentEvent::Item(Item {
            id: id.into(),
            kind: ItemKind::Tool {
                name: "shell".into(),
                target: target.into(),
            },
            status,
        })
    };
    let inside = "/bin/zsh -lc 'printf hi > hello.txt'";
    let outside = "/bin/zsh -lc 'printf hi > /scratch/work/outside/x.txt'";
    assert!(events.contains(&command(
        "exec-4a277bfb-fbcf-4639-9d06-72c62382bfe9",
        inside,
        Status::Running
    )));
    assert!(events.contains(&command(
        "exec-4a277bfb-fbcf-4639-9d06-72c62382bfe9",
        inside,
        Status::Done
    )));
    assert!(events.contains(&command(
        "exec-6865213f-e30d-465c-a2b8-6286948a84d9",
        outside,
        Status::Failed
    )));
}

#[tokio::test]
async fn interrupt_stops_a_running_turn_and_is_false_when_idle() {
    let (spawner, _) = replay(INTERRUPT);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver.open(codex_config(Access::ReadOnly)).await.unwrap();
    assert!(
        !session.interrupt().await.unwrap(),
        "nothing is running before the first turn"
    );

    session
        .prompt(turn("Count from 1 to 400, one number per line."))
        .await
        .unwrap();
    assert!(
        session.prompt(turn("again")).await.is_err(),
        "one turn at a time"
    );
    while !matches!(next(session.as_mut()).await, AgentEvent::Delta { .. }) {}
    assert!(session.interrupt().await.unwrap());

    let (_, outcome) = finish(session.as_mut()).await;
    assert_eq!(outcome.status, Status::Stopped);
    assert_eq!(outcome.failure, None);
    assert!(outcome.reusable);
    assert!(!session.interrupt().await.unwrap());
}

#[tokio::test]
async fn probe_reports_version_login_and_models() {
    let (spawner, _) = replay(PROBE);
    let probe = CodexDriver::with_spawner(spawner).probe().await;

    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("0.169.0"));
    assert_eq!(
        probe.auth,
        Auth::SignedIn {
            method: "chatgpt".into()
        }
    );
    assert_eq!(probe.models[0].id, "gpt-6.1-sol");
    assert_eq!(probe.models[0].name, "GPT-6.1-Sol");
    assert_eq!(probe.note, None);
}

#[tokio::test]
async fn probe_of_a_signed_out_cli_says_so() {
    let (spawner, _) = replay(PROBE_SIGNED_OUT);
    let probe = CodexDriver::with_spawner(spawner).probe().await;

    assert!(probe.installed);
    assert_eq!(probe.auth, Auth::SignedOut);
}

#[tokio::test]
async fn probe_of_a_missing_cli_is_a_state_not_an_error() {
    let probe = CodexDriver::with_spawner(not_installed()).probe().await;

    assert!(!probe.installed);
    assert!(probe.note.is_some());
}

#[tokio::test]
async fn losing_codex_mid_turn_ends_the_turn_as_a_transport_failure() {
    let (spawner, _) = common::watched(common::dies_before(
        INTERRUPT,
        r#""method": "turn/interrupt""#,
    ));
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver.open(codex_config(Access::ReadOnly)).await.unwrap();
    session
        .prompt(turn("Count from 1 to 400, one number per line."))
        .await
        .unwrap();

    let (_, outcome) = finish(session.as_mut()).await;
    assert_eq!(outcome.status, Status::Failed);
    assert_eq!(
        outcome.failure.map(|f| f.class),
        Some(nit_agents::FailureClass::Transport)
    );
    assert!(!outcome.reusable);
}

#[tokio::test]
async fn dropping_a_session_stops_its_turn_and_dropping_the_driver_stops_codex() {
    // The replayed server stays up until it is killed, waiting for a line nobody sends.
    let alive = INTERRUPT.replace(r#"{"exit": 0}"#, r#"{"expect_outbound": {"never": true}}"#);
    let (spawner, seen) = common::watched(alive);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver.open(codex_config(Access::ReadOnly)).await.unwrap();
    session
        .prompt(turn("Count from 1 to 400, one number per line."))
        .await
        .unwrap();
    while !matches!(next(session.as_mut()).await, AgentEvent::Delta { .. }) {}

    drop(session);
    common::eventually(|| seen.sent("turn/interrupt")).await;
    assert!(!seen.killed(), "the server outlives a session");

    drop(driver);
    common::eventually(|| seen.killed()).await;
}

const PATCH: &str = include_str!("transcripts/codex_patch.ndjson");

#[tokio::test]
async fn a_file_change_request_names_the_files_it_would_write() {
    let (spawner, _) = replay(PATCH);
    let driver = CodexDriver::with_spawner(spawner);
    let mut session = driver.open(codex_config(Access::Edit)).await.unwrap();
    session
        .prompt(turn("Use your apply_patch tool (not a shell command) to create the file /scratch/work/outside/patch.txt containing hi. If that is blocked, request approval for it. If declined, stop."))
        .await
        .unwrap();

    let mut events = Vec::new();
    let request = loop {
        match next(session.as_mut()).await {
            AgentEvent::Request(request) => break request,
            other => events.push(other),
        }
    };
    assert_eq!(request.resources, ["/scratch/work/outside/patch.txt"]);
    session.respond(request.id, Decision::Reject).await.unwrap();

    let (rest, outcome) = finish(session.as_mut()).await;
    events.extend(rest);
    assert_eq!(outcome.status, Status::Done);
    let patch = ItemKind::Edit {
        path: "/scratch/work/outside/patch.txt".into(),
    };
    assert!(events.contains(&AgentEvent::Item(Item {
        id: "exec-eeb1acc1-fbe7-47b2-974f-afad94fd7290".into(),
        kind: patch,
        status: Status::Failed
    })));
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::Item(Item { kind: ItemKind::Reasoning(r), .. }) if r.is_empty())),
        "reasoning with no summary is nothing to show"
    );
}

const TOOLS: &str = include_str!("transcripts/codex_tools.ndjson");
const KEY: &str = include_str!("transcripts/codex_key.ndjson");

#[tokio::test]
async fn nits_tools_are_the_threads_mcp_server() {
    let (spawner, _) = replay(TOOLS);
    let driver = CodexDriver::with_spawner(spawner);
    let token = "0123456789abcdef0123456789abcdef";
    let names = [
        "read_guideline",
        "file_diff",
        "grep",
        "multi_grep",
        "find_files",
    ];
    let mut session = driver
        .open(SessionConfig {
            tools: Some(nit_agents::ToolServer {
                url: format!("http://127.0.0.1:47321/mcp/{token}"),
                token: token.into(),
                names: names.map(str::to_owned).to_vec(),
            }),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();
    session
        .prompt(turn("Call the grep tool once with query hello, then reply with exactly the text it returned and nothing else."))
        .await
        .unwrap();
    let (events, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.status, Status::Done);
    let grep = |status| {
        AgentEvent::Item(Item {
            id: "exec-fdf0a3c6-21b7-4cc8-b03b-56c8b0b6bbfb".into(),
            kind: ItemKind::Tool {
                name: "grep".into(),
                target: "hello".into(),
            },
            status,
        })
    };
    assert!(events.contains(&grep(Status::Running)));
    assert!(events.contains(&grep(Status::Done)));
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::Request(_))),
        "nit's tools need no approval"
    );
}

#[tokio::test]
async fn a_users_own_nit_mcp_server_is_disabled_and_nits_tools_use_another_name() {
    let token = "0123456789abcdef0123456789abcdef";
    let url = format!("http://127.0.0.1:47321/mcp/{token}");
    let names = [
        "read_guideline",
        "file_diff",
        "grep",
        "multi_grep",
        "find_files",
    ];
    let mut steps: Vec<serde_json::Value> = ASK
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // `codex mcp add nit -- nit mcp`: a stdio server in the user's config.
    let read = steps
        .iter_mut()
        .find(|step| step["emit_inbound"]["id"] == 2)
        .unwrap();
    read["emit_inbound"]["result"]["config"]["mcp_servers"] =
        json!({"nit": {"command": "nit", "args": ["mcp"]}});
    let start = steps
        .iter_mut()
        .find(|step| step["expect_outbound"]["method"] == "thread/start")
        .unwrap();
    start["expect_outbound"]["params"]["config"]["mcp_servers"] = json!({
        "nit": {"enabled": false},
        "nit-review": {
            "enabled": true,
            "url": url.clone(),
            "http_headers": {"Authorization": format!("Bearer {token}")},
            "enabled_tools": names,
            "default_tools_approval_mode": "approve",
            "startup_timeout_sec": 10,
            "tool_timeout_sec": 60,
        },
    });
    let transcript = steps
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let (spawner, seen) = common::watched(transcript);
    let driver = CodexDriver::with_spawner(spawner);
    let _session = driver
        .open(SessionConfig {
            tools: Some(nit_agents::ToolServer {
                url: url.clone(),
                token: token.into(),
                names: names.map(str::to_owned).to_vec(),
            }),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();

    let start = seen
        .sent
        .lock()
        .unwrap()
        .iter()
        .find(|line| line.contains("\"thread/start\""))
        .cloned()
        .unwrap();
    let start: serde_json::Value = serde_json::from_str(&start).unwrap();
    let servers = &start["params"]["config"]["mcp_servers"];
    assert_eq!(
        servers["nit"],
        json!({"enabled": false}),
        "the user's own nit server is turned off, not merged with nit's"
    );
    assert_eq!(servers["nit-review"]["url"], json!(url));
}

#[tokio::test]
async fn a_saved_key_runs_its_own_server_and_a_refused_one_is_an_auth_failure() {
    let (spawner, launches) = replay(KEY);
    let driver = CodexDriver::with_spawner(spawner);
    let key = "sk-proj-nitfakekeynitfakekeynitfakekey";
    let mut session = driver
        .open(SessionConfig {
            credential: nit_agents::Credential::Key(key.into()),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();
    session.prompt(turn("Say hi.")).await.unwrap();
    let (_, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.status, Status::Failed);
    assert_eq!(
        outcome.failure.map(|f| f.class),
        Some(nit_agents::FailureClass::Auth)
    );
    let launch = launches.lock().unwrap()[0].clone();
    assert_eq!(launch.env, [("OPENAI_API_KEY".to_owned(), key.to_owned())]);
    assert!(launch
        .args
        .contains(&r#"model_provider="nit_openai""#.to_owned()));
    assert!(
        !launch.args.join(" ").contains(key),
        "the key is not on the command line"
    );
}

#[tokio::test]
async fn codex_has_no_shell_or_file_reader_of_its_own_reading_or_editing() {
    for (transcript, access) in [(ASK, Access::ReadOnly), (EDIT, Access::Edit)] {
        let (spawner, seen) = common::watched(transcript.to_owned());
        let driver = CodexDriver::with_spawner(spawner);
        let _session = driver.open(codex_config(access)).await.unwrap();
        let start = seen
            .sent
            .lock()
            .unwrap()
            .iter()
            .find(|line| line.contains("\"thread/start\""))
            .cloned()
            .unwrap();
        let start: serde_json::Value = serde_json::from_str(&start).unwrap();
        let features = &start["params"]["config"]["features"];
        for tool in ["shell_tool", "unified_exec", "view_image"] {
            assert_eq!(features[tool], false, "{tool} is off for {access:?}");
        }
    }
}

#[tokio::test]
async fn the_checkouts_own_codex_config_is_left_unloaded() {
    let (spawner, seen) = common::watched(EDIT.to_owned());
    let driver = CodexDriver::with_spawner(spawner);
    let _session = driver.open(codex_config(Access::Edit)).await.unwrap();
    assert!(
        seen.sent(r#""projects":{"/scratch/work/codex":{"trust_level":"untrusted"}}"#),
        "the checkout is untrusted, so Codex skips its .codex/config.toml"
    );
}

/// `step` with nit's call ids (and the answers to them) moved up by `by`.
fn renumbered(mut step: serde_json::Value, by: u64) -> String {
    for (kind, from_nit) in [("expect_outbound", true), ("emit_inbound", false)] {
        let Some(frame) = step.get_mut(kind) else {
            continue;
        };
        let id = frame["id"].as_u64().filter(|&id| id >= 2);
        if let (Some(id), true) = (id, frame.get("method").is_some() == from_nit) {
            frame["id"] = json!(id + by);
        }
    }
    step.to_string()
}

#[tokio::test]
async fn dropping_an_older_session_of_a_thread_leaves_the_newer_one_its_frames() {
    let steps: Vec<serde_json::Value> = RESUME
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let resumed = steps
        .iter()
        .position(|step| step["emit_inbound"]["id"] == 3)
        .unwrap();
    let twice: Vec<String> = steps[..=resumed]
        .iter()
        .map(ToString::to_string)
        .chain(steps[3..].iter().map(|step| renumbered(step.clone(), 2)))
        .collect();
    let (spawner, _) = common::watched(twice.join("\n"));
    let driver = CodexDriver::with_spawner(spawner);
    let resume = || SessionConfig {
        output: Some(schema()),
        resume: Some(THREAD.into()),
        ..codex_config(Access::ReadOnly)
    };
    let older = driver.open(resume()).await.unwrap();
    let mut newer = driver.open(resume()).await.unwrap();
    drop(older);

    newer
        .prompt(turn("Add 1 to your previous answer."))
        .await
        .unwrap();
    let (_, outcome) = finish(newer.as_mut()).await;
    assert_eq!(outcome.structured, Some(json!({"answer": "5"})));
}

#[tokio::test]
async fn an_accounts_folder_becomes_codexs_home() {
    let (spawner, launches) = replay(KEY);
    let driver = CodexDriver::with_spawner(spawner);
    let key = "sk-proj-nitfakekeynitfakekeynitfakekey";
    let mut session = driver
        .open(SessionConfig {
            credential: nit_agents::Credential::Key(key.into()),
            config_dir: Some("/home/me/.codex-work".into()),
            ..codex_config(Access::ReadOnly)
        })
        .await
        .unwrap();
    session.prompt(turn("Say hi.")).await.unwrap();
    let _ = finish(session.as_mut()).await;
    let launch = launches.lock().unwrap()[0].clone();
    assert!(
        launch
            .env
            .contains(&("CODEX_HOME".to_owned(), "/home/me/.codex-work".to_owned())),
        "{:?}",
        launch.env
    );
}
