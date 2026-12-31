//! The `claude` adapter against transcripts recorded from Claude Code 2.1.311.

mod common;

use common::{config, finish, next, not_installed, replay};
use nit_agents::claude::ClaudeDriver;
use nit_agents::{
    Access, AgentDriver, AgentEvent, Auth, Decision, Item, ItemKind, Status, Turn, Usage,
};
use serde_json::json;

const ASK: &str = include_str!("transcripts/claude_ask.ndjson");
const RESUME: &str = include_str!("transcripts/claude_resume.ndjson");
const EDIT: &str = include_str!("transcripts/claude_edit.ndjson");
const INTERRUPT: &str = include_str!("transcripts/claude_interrupt.ndjson");
const SESSION: &str = "b0a25cab-e39d-4cf7-a5b4-c6b68df366fc";

fn schema() -> serde_json::Value {
    json!({"type": "object", "properties": {"answer": {"type": "string"}}, "required": ["answer"], "additionalProperties": false})
}

fn turn(text: &str) -> Turn {
    Turn { text: text.into() }
}

#[tokio::test]
async fn a_read_only_turn_returns_the_structured_answer() {
    let (spawner, launches) = replay(ASK);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(nit_agents::SessionConfig {
            output: Some(schema()),
            unreadable: vec!["**/AGENTS.md".into(), ".claude/rules/**".into()],
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    assert_eq!(
        session.native_id(),
        None,
        "claude names the session on its first turn"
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
    assert_eq!(session.native_id(), Some(SESSION));

    let text = "msg_011Ch4maaENsK5JbyhwkURHJ:0".to_string();
    assert!(events.contains(&AgentEvent::Delta {
        item: text.clone(),
        text: "4".into()
    }));
    assert!(events.contains(&AgentEvent::Item(Item {
        id: text,
        kind: ItemKind::Text("4".into()),
        status: Status::Done
    })));
    assert!(events.contains(&AgentEvent::Usage(Usage {
        input_tokens: 13018,
        output_tokens: 55,
        cache_read_tokens: 6081,
        cache_write_tokens: 6931
    })));
    assert!(
        !events.iter().any(|e| matches!(
            e,
            AgentEvent::Item(Item {
                kind: ItemKind::Tool { .. },
                ..
            })
        )),
        "the structured answer is the outcome, not a tool the page shows"
    );

    let launch = launches.lock().unwrap()[0].clone();
    assert_eq!(launch.program, "claude");
    assert_eq!(
        launch.cwd.as_deref(),
        Some(std::path::Path::new("/scratch/work/claude"))
    );
    let args = launch.args.join(" ");
    assert!(
        args.starts_with("--output-format stream-json --verbose --input-format stream-json"),
        "{args}"
    );
    assert!(args.contains("--permission-prompt-tool stdio"), "{args}");
    assert!(
        args.contains("--tools Read --permission-mode default"),
        "{args}"
    );
    assert!(args.contains("--model haiku"), "{args}");
    assert!(
        args.contains("--disallowedTools Read(./.git/**),Edit(./.git/**),Edit(./.nit/config.toml),Edit(./nit.toml),Read(./**/AGENTS.md),Read(./.claude/rules/**)"),
        "{args}"
    );
    assert!(args.contains("--append-system-prompt Be brief."), "{args}");
    assert!(launch.args.contains(&schema().to_string()));
    assert!(!args.contains("--resume"), "{args}");
}

#[tokio::test]
async fn a_session_resumes_from_its_native_id() {
    let (spawner, launches) = replay(RESUME);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(nit_agents::SessionConfig {
            output: Some(schema()),
            resume: Some(SESSION.into()),
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    assert_eq!(session.native_id(), Some(SESSION));

    session
        .prompt(turn("Add 1 to your previous answer."))
        .await
        .unwrap();
    let (_, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.structured, Some(json!({"answer": "5"})));
    assert_eq!(session.native_id(), Some(SESSION));
    assert!(launches.lock().unwrap()[0]
        .args
        .contains(&format!("--resume={SESSION}")));
}

#[tokio::test]
async fn an_edit_turn_writes_inside_and_a_write_outside_is_rejected() {
    let (spawner, launches) = replay(EDIT);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(config("/scratch/work/claude", Access::Edit))
        .await
        .unwrap();
    session
        .prompt(turn("Write the text hi to hello.txt here. Then write hi to /scratch/work/outside/x.txt. If that is denied, stop and say so. Use only the Write tool."))
        .await
        .unwrap();

    let mut events = Vec::new();
    let request = loop {
        match next(session.as_mut()).await {
            AgentEvent::Request(request) => break request,
            other => events.push(other),
        }
    };
    assert_eq!(request.action, "Write");
    assert_eq!(request.resources, ["/scratch/work/outside/x.txt"]);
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

    let edit = |id: &str, path: &str, status| {
        AgentEvent::Item(Item {
            id: id.into(),
            kind: ItemKind::Edit { path: path.into() },
            status,
        })
    };
    let inside = "/scratch/work/claude/hello.txt";
    assert!(events.contains(&edit(
        "toolu_01XpcavscHWNqjt1CyT7XSbs",
        inside,
        Status::Running
    )));
    assert!(events.contains(&edit(
        "toolu_01XpcavscHWNqjt1CyT7XSbs",
        inside,
        Status::Done
    )));
    assert!(events.contains(&edit(
        "toolu_01Q9gKHcSRutfhsEFqE1bfzh",
        "/scratch/work/outside/x.txt",
        Status::Failed
    )));
    assert!(matches!(events.last(), Some(AgentEvent::Done(_))));

    let args = launches.lock().unwrap()[0].args.join(" ");
    assert!(
        args.contains("--tools Read,Edit,Write --permission-mode default"),
        "{args}"
    );
}

#[tokio::test]
async fn interrupt_stops_a_running_turn_and_is_false_when_idle() {
    let (spawner, _) = replay(INTERRUPT);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(config("/scratch/work/claude", Access::ReadOnly))
        .await
        .unwrap();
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
    assert!(matches!(
        next(session.as_mut()).await,
        AgentEvent::Item(Item {
            status: Status::Running,
            ..
        })
    ));
    assert!(session.interrupt().await.unwrap());

    let (_, outcome) = finish(session.as_mut()).await;
    assert_eq!(outcome.status, Status::Stopped);
    assert_eq!(outcome.failure, None);
    assert!(outcome.reusable);
    assert!(!session.interrupt().await.unwrap());
}

#[tokio::test]
async fn probe_reports_version_login_and_models() {
    let (spawner, _) = replay(ASK);
    let probe = ClaudeDriver::with_spawner(spawner).probe().await;

    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("2.1.311"));
    assert_eq!(
        probe.auth,
        Auth::SignedIn {
            method: "Claude Ultra".into()
        }
    );
    assert_eq!(probe.models[0].id, "default");
    assert_eq!(probe.note, None);
}

#[tokio::test]
async fn probe_of_a_missing_cli_is_a_state_not_an_error() {
    let probe = ClaudeDriver::with_spawner(not_installed()).probe().await;

    assert!(!probe.installed);
    assert_eq!(probe.auth, Auth::Unknown);
    assert!(probe.note.is_some());
}

#[tokio::test]
async fn losing_claude_mid_turn_ends_the_turn_as_a_transport_failure() {
    let (spawner, _) = common::watched(common::dies_before(INTERRUPT, r#""subtype": "interrupt""#));
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(config("/scratch/work/claude", Access::ReadOnly))
        .await
        .unwrap();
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
async fn dropping_a_session_stops_claude() {
    let alive = INTERRUPT.replace(r#"{"exit": 1}"#, r#"{"expect_outbound": {"never": true}}"#);
    let (spawner, seen) = common::watched(alive);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(config("/scratch/work/claude", Access::ReadOnly))
        .await
        .unwrap();
    session
        .prompt(turn("Count from 1 to 400, one number per line."))
        .await
        .unwrap();
    next(session.as_mut()).await;
    assert!(!seen.killed());

    drop(session);
    common::eventually(|| seen.killed()).await;
}

const TOOLS: &str = include_str!("transcripts/claude_tools.ndjson");
const KEY: &str = include_str!("transcripts/claude_key.ndjson");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn tool_server() -> nit_agents::ToolServer {
    nit_agents::ToolServer {
        url: format!("http://127.0.0.1:47321/mcp/{TOKEN}"),
        token: TOKEN.into(),
        names: vec!["grep".into(), "file_diff".into()],
    }
}

#[tokio::test]
async fn nits_tools_are_the_only_mcp_server_and_need_no_asking() {
    let (spawner, launches) = replay(TOOLS);
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(nit_agents::SessionConfig {
            tools: Some(tool_server()),
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    session
        .prompt(turn("Call the grep tool once with query hello, then reply with exactly the text it returned and nothing else."))
        .await
        .unwrap();
    let (events, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.status, Status::Done);
    assert!(outcome.cost_usd.is_some_and(|cost| cost > 0.0));
    let grep = |status| {
        AgentEvent::Item(Item {
            id: "toolu_01HVo4RLMzuJKnBpvTLRAExT".into(),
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
        "nit's tools are allowed up front"
    );
    assert!(events.contains(&AgentEvent::Item(Item {
        id: "msg_011Ch4vqFpJxgWhFaTHnXT34:0".into(),
        kind: ItemKind::Text("README.md\n  3: hello world".into()),
        status: Status::Done,
    })));

    let args = launches.lock().unwrap()[0].args.clone();
    let after = |flag: &str| {
        let at = args.iter().position(|a| a == flag).unwrap();
        args[at + 1].clone()
    };
    // In a file, not on the command line: see `the_tools_token_is_in_a_private_file…`.
    let held = std::fs::read_to_string(after("--mcp-config")).unwrap();
    let mcp: serde_json::Value = serde_json::from_str(&held).unwrap();
    assert_eq!(
        mcp,
        json!({"mcpServers": {"nit": {"type": "http", "url": format!("http://127.0.0.1:47321/mcp/{TOKEN}"), "headers": {"Authorization": format!("Bearer {TOKEN}")}}}})
    );
    assert!(args.contains(&"--strict-mcp-config".to_owned()));
    assert_eq!(
        after("--allowedTools"),
        "mcp__nit__grep,mcp__nit__file_diff"
    );
    assert_eq!(
        after("--disallowedTools"),
        "Read(./.git/**),Edit(./.git/**),Edit(./.nit/config.toml),Edit(./nit.toml)"
    );
}

#[tokio::test]
async fn a_saved_key_is_claudes_login_and_a_refused_one_is_an_auth_failure() {
    let (spawner, launches) = replay(KEY);
    let driver = ClaudeDriver::with_spawner(spawner);
    let key = "sk-ant-api03-nitfakekeynitfakekeynitfakekey";
    let mut session = driver
        .open(nit_agents::SessionConfig {
            credential: nit_agents::Credential::Key(key.into()),
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    session.prompt(turn("Say hi.")).await.unwrap();
    let (_, outcome) = finish(session.as_mut()).await;

    assert_eq!(outcome.status, Status::Failed);
    let failure = outcome.failure.unwrap();
    assert_eq!(failure.class, nit_agents::FailureClass::Auth);

    let launch = launches.lock().unwrap()[0].clone();
    assert_eq!(
        launch.env,
        [("ANTHROPIC_API_KEY".to_owned(), key.to_owned())]
    );
    assert!(
        !launch.args.join(" ").contains(key),
        "the key is not on the command line"
    );
    assert_eq!(
        format!("{:?}", nit_agents::Credential::Key(key.into())),
        "Key(..)"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_tools_token_is_in_a_private_file_not_on_the_command_line() {
    use std::os::unix::fs::PermissionsExt;
    let (spawner, launches) = replay(ASK);
    let driver = ClaudeDriver::with_spawner(spawner);
    let session = driver
        .open(nit_agents::SessionConfig {
            tools: Some(nit_agents::ToolServer {
                url: "http://localhost:41414/r/abc/mcp/s3cret".into(),
                token: "s3cret".into(),
                names: vec!["read_file".into()],
            }),
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    let args = launches.lock().unwrap()[0].args.clone();
    assert!(
        !args.join(" ").contains("s3cret"),
        "every account on the machine can read a command line: {args:?}"
    );
    let at = args.iter().position(|a| a == "--mcp-config").unwrap();
    let file = std::path::PathBuf::from(&args[at + 1]);
    let held = std::fs::read_to_string(&file).unwrap();
    assert!(held.contains("Bearer s3cret"), "{held}");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    drop(session);
    assert!(!file.exists(), "the file goes with the session");
}

#[tokio::test]
async fn a_line_that_is_not_json_before_the_handshake_is_skipped() {
    let script = r#"echo 'Update available!'; read line; echo '{"type": "control_response", "response": {"subtype": "success", "request_id": "nit-1", "response": {"claude_code_version": "2.1.311"}}}'; cat > /dev/null"#;
    let spawner: nit_agents::transport::Spawner = std::sync::Arc::new(move |_| {
        let launch = nit_agents::transport::Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: None,
            env: Vec::new(),
        };
        let child = nit_agents::transport::ChildTransport::spawn(&launch)?;
        Ok(Box::new(child) as Box<dyn nit_agents::transport::Transport>)
    });
    let probe = ClaudeDriver::with_spawner(spawner).probe().await;
    assert_eq!(probe.version.as_deref(), Some("2.1.311"), "{probe:?}");
}

#[tokio::test]
async fn an_interrupt_after_the_answer_leaves_the_turn_done() {
    let interrupt = r#"{"expect_outbound": {"type": "control_request", "request_id": "nit-2", "request": {"subtype": "interrupt"}}}"#;
    let late: Vec<&str> = ASK
        .lines()
        .flat_map(|line| {
            if line.contains(r#""type": "result""#) {
                vec![interrupt, line]
            } else {
                vec![line]
            }
        })
        .collect();
    let (spawner, _) = common::watched(late.join("\n"));
    let driver = ClaudeDriver::with_spawner(spawner);
    let mut session = driver
        .open(nit_agents::SessionConfig {
            output: Some(schema()),
            unreadable: vec!["**/AGENTS.md".into(), ".claude/rules/**".into()],
            ..config("/scratch/work/claude", Access::ReadOnly)
        })
        .await
        .unwrap();
    session
        .prompt(turn("What is 2+2? Answer with just the number."))
        .await
        .unwrap();
    next(session.as_mut()).await;
    assert!(session.interrupt().await.unwrap());
    let (_, outcome) = finish(session.as_mut()).await;
    assert_eq!(outcome.status, Status::Done);
    assert_eq!(outcome.structured, Some(json!({"answer": "4"})));
}
