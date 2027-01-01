//! Fixtures the jobs' tests share, and the tests that run a whole job.

use std::collections::BTreeMap;

use nit_agents::transport::{ReplayTransport, Spawner, Transport};
use nit_agents::{AgentDriver, AgentSession, Credential};
use nit_app::types::{Lens, Place, Side};

use super::*;

pub(super) const CLAUDE_ASK: &str =
    include_str!("../../../nit-agents/tests/transcripts/claude_ask.ndjson");
pub(super) const CLAUDE_EDIT: &str =
    include_str!("../../../nit-agents/tests/transcripts/claude_edit.ndjson");
pub(super) const CLAUDE_INTERRUPT: &str =
    include_str!("../../../nit-agents/tests/transcripts/claude_interrupt.ndjson");
pub(super) const CODEX_ASK: &str =
    include_str!("../../../nit-agents/tests/transcripts/codex_ask.ndjson");
pub(super) const CODEX_EDIT: &str =
    include_str!("../../../nit-agents/tests/transcripts/codex_edit.ndjson");

/// A spawner that starts nothing: the agent isn't installed.
pub(super) fn no_agent() -> Spawner {
    Arc::new(|l| {
        Err(nit_agents::transport::TransportError::NotInstalled {
            program: l.program.clone(),
        })
    })
}

pub(super) fn replay(transcript: &'static str) -> Spawner {
    Arc::new(move |_| Ok(Box::new(ReplayTransport::from_ndjson(transcript)?) as Box<dyn Transport>))
}

/// `transcript` with what nit sends changed by `edit`, called with each outbound frame's method
/// and params: a recording made with one job's instructions, replayed for another's.
fn sent_as(transcript: &str, edit: impl Fn(&str, &mut Value)) -> &'static str {
    let lines: Vec<String> = transcript
        .lines()
        .map(|line| {
            let mut step: Value = serde_json::from_str(line).unwrap();
            if let Some(frame) = step.get_mut("expect_outbound") {
                let method = frame["method"].as_str().unwrap_or_default().to_owned();
                if let Some(params) = frame.get_mut("params") {
                    edit(&method, params);
                }
            }
            step.to_string()
        })
        .collect();
    lines.join("\n").leak()
}

pub(super) async fn session(
    driver: &dyn AgentDriver,
    cwd: &str,
    access: Access,
) -> Box<dyn AgentSession> {
    let config = SessionConfig {
        cwd: cwd.into(),
        access,
        instructions: "Be brief.".into(),
        tools: None,
        model: None,
        effort: None,
        credential: Credential::External,
        config_dir: None,
        resume: None,
        output: None,
        unreadable: Vec::new(),
    };
    driver.open(config).await.unwrap()
}

/// A stand-in for Anthropic's API: each request is answered with the next stream in
/// `answers`, as events of a message. No model is called.
pub(super) async fn stand_in(answers: Vec<Vec<Value>>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let answers = Arc::new(std::sync::Mutex::new(answers.into_iter()));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let answers = Arc::clone(&answers);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).to_lowercase();
                    let Some(at) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let length: usize = text[..at]
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map_or(0, |n| n.trim().parse().unwrap());
                    if raw.len() >= at + 4 + length {
                        break;
                    }
                }
                let events = answers.lock().unwrap().next().unwrap();
                let mut body = String::new();
                for e in &events {
                    use std::fmt::Write as _;
                    let kind = e["type"].as_str().unwrap();
                    let _ = write!(body, "event: {kind}\ndata: {e}\n\n");
                }
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    url
}

/// A message as Anthropic streams it: text, or tool calls `(id, name, input)`.
pub(super) fn message(text: &str, calls: &[(&str, &str, Value)]) -> Vec<Value> {
    let mut out = vec![
        json!({"type": "message_start", "message": {"id": "msg", "usage": {"input_tokens": 3}}}),
    ];
    let mut i = 0;
    if !text.is_empty() {
        out.extend([
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
            json!({"type": "content_block_stop", "index": 0}),
        ]);
        i = 1;
    }
    for (id, name, input) in calls {
        out.extend([
            json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
            json!({"type": "content_block_stop", "index": i}),
        ]);
        i += 1;
    }
    let stop = if calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };
    out.extend([
        json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 2}}),
        json!({"type": "message_stop"}),
    ]);
    out
}

pub(super) fn engine(url: &str) -> Setup {
    Setup {
        runs: RunsOn::Nit(nit_agents::api::Provider {
            kind: nit_agents::api::Kind::Anthropic,
            base: Some(url.to_owned()),
            key: Some("sk-ant-test".into()),
        }),
        ..claude()
    }
}

/// An Ask and a reading guide on nit's own engine: the answer streams and is kept, the
/// conversation is marked as the engine's, and a structured job answers its JSON.
#[tokio::test]
async fn nits_own_engine_answers_a_question_and_a_structured_job() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let none = no_agent();
    let agent = test_agent_with(
        "/scratch/work/nit",
        Arc::clone(&store),
        live,
        Arc::clone(&none),
        none,
    );
    let chapters = r#"{"chapters": [{"title": "All", "why": "One file.", "files": ["a.ts"]}]}"#;
    let url = stand_in(vec![message("4", &[]), message(chapters, &[])]).await;
    let at = Place {
        path: "a.ts".into(),
        side: Side::Additions,
        start: 1,
        end: 2,
    };
    let prompt = "What is 2+2?";
    let finish = Finish::Ask {
        at: at.clone(),
        anchor: vec!["x".into()],
        question: prompt.into(),
    };
    agent
        .run_job(question(prompt, finish), Ok(engine(&url)))
        .unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Done, "{:?}", job.error);
    assert_eq!(job.answer, "4");
    assert!(job
        .session_id
        .as_deref()
        .is_some_and(|id| id.starts_with("nit-")));
    assert_eq!(store.asks().unwrap()[0].turns[0].answer, "4");

    let guide = Finish::Guide {
        patch: Arc::new(String::new()),
        key: "guide:test".into(),
    };
    agent
        .run_job(question(prompt, guide), Ok(engine(&url)))
        .unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Done, "{:?}", job.error);
}

/// A co-review whose answer leaves a changed file unchecked is sent back once, in the same
/// conversation, to check it; the report is the two turns together, with nothing left open,
/// and nit's own reading of the tests stays apart from what the reviewer couldn't check.
#[tokio::test]
async fn a_review_that_leaves_something_unchecked_is_sent_back_to_check_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "a")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "a")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.ts"), "let a = 1;\n").unwrap();
    std::fs::write(root.join("b.ts"), "let b = 1;\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    std::fs::write(root.join("a.ts"), "let a = 2;\n").unwrap();
    std::fs::write(root.join("b.ts"), "let b = 2;\n").unwrap();
    git(&["commit", "-qam", "change"]);

    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let none = no_agent();
    let agent = test_agent_with(
        root.to_str().unwrap(),
        Arc::clone(&store),
        live,
        Arc::clone(&none),
        none,
    );
    let answer = |covered: &[&str], unchecked: Value| {
        let covered: Vec<Value> = covered
            .iter()
            .map(|p| json!({"path": p, "note": format!("read {p}")}))
            .collect();
        json!({"findings": [], "summary": "Two constants change.", "covered": covered, "traced": [], "cleared": [], "unchecked": unchecked, "resolved": [], "structure": {"said": "Each file sets its own.", "notes": []}}).to_string()
    };
    let first = answer(
        &["a.ts"],
        json!([{"path": "b.ts", "what": "I didn't read b.ts."}]),
    );
    let second = answer(&["b.ts"], json!([]));
    let url = stand_in(vec![message(&first, &[]), message(&second, &[])]).await;
    let gap = nit_app::types::Unchecked {
        path: Some("a.ts".into()),
        what: "`a` (line 1) changed, and no test uses it.".into(),
    };
    let request = JobRequest {
        parts: vec![Part {
            prompt: "Review the change.".into(),
            files: vec!["a.ts".into(), "b.ts".into()],
        }],
        ..question(
            "",
            Finish::Review(Box::new(ReviewDone {
                guidelines: Guidelines::default(),
                nits: false,
                merge_base: base,
                key: "coreview:test".into(),
                categories: BTreeMap::new(),
                lens: Lens::General,
                head: String::new(),
                since: None,
                earlier: Vec::new(),
                gaps: vec![gap.clone()],
                security: Vec::new(),
                posted: Vec::new(),
            })),
        )
    };
    agent.run_job(request, Ok(engine(&url))).unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Done, "{:?}", job.error);
    let report = job.report.unwrap();
    let covered: Vec<&str> = report.covered.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(covered, ["a.ts", "b.ts"]);
    assert_eq!(report.unchecked, []);
    assert_eq!(report.unread, Vec::<String>::new());
    assert_eq!(report.untested, [gap]);
}

pub(super) fn test_agent_with(
    cwd: &str,
    store: Arc<Store>,
    live: broadcast::Sender<String>,
    claude: Spawner,
    codex: Spawner,
) -> Agent {
    let license = Arc::new(License::unlocked_for_tests(Arc::clone(&store)));
    Agent::with_drivers(
        Path::new(cwd),
        "p",
        store,
        live,
        (
            Box::new(ClaudeDriver::with_spawner(claude)),
            Box::new(CodexDriver::with_spawner(codex)),
        ),
        |_| {},
        license,
    )
}

/// The page draws what was read as it is read: each changed file once, in the order it came.
#[test]
fn a_changed_file_is_counted_once_in_the_order_it_was_first_read() {
    let changed = HashSet::from(["a.ts", "b.ts", "c.ts"]);
    let read = Mutex::new(HashSet::new());
    let first = newly_read("b.ts:1-40 | lib/other.ts", &changed, &read);
    let second = newly_read("a.ts | b.ts:80", &changed, &read);
    assert_eq!(
        (first, second),
        (vec!["b.ts".to_owned()], vec!["a.ts".to_owned()])
    );
    assert_eq!(read.into_inner().unwrap().len(), 2);
}

#[tokio::test]
async fn a_streamed_answer_replays_as_one_and_an_end_is_never_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, _) = broadcast::channel(16);
    let none = no_agent();
    let agent = test_agent_with("/repo", store, live, Arc::clone(&none), none);
    let delta = |t: &str| LiveEvent::Delta { text: t.into() };
    let _held = agent.reserve().unwrap();
    for event in [
        delta("a"),
        delta("b"),
        LiveEvent::Text { text: "t".into() },
        delta("c"),
    ] {
        agent.inner.emit(event);
    }
    assert_eq!(
        agent.replay(),
        [
            delta("ab"),
            LiveEvent::Text { text: "t".into() },
            delta("c")
        ]
    );
    agent.inner.release(Some(&delta("the end")));
    let _next = agent.reserve().unwrap();
    assert_eq!(agent.replay(), []);
}

#[tokio::test]
async fn undo_waits_for_the_slot_and_gives_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, _) = broadcast::channel(16);
    let none = no_agent();
    let agent = test_agent_with("/repo", store, live, Arc::clone(&none), none);
    let held = agent.reserve().unwrap();
    assert_eq!(agent.undo().await.unwrap_err(), BUSY);
    agent.inner.lock().stop = None;
    drop(held);
    assert!(agent
        .undo()
        .await
        .unwrap_err()
        .contains("no finished agent pass"));
    assert!(!agent.busy(), "undo gives the slot back");
}

#[tokio::test]
async fn read_only_jobs_cannot_read_the_checkouts_guidelines_but_apply_can() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, _) = broadcast::channel(16);
    let none = no_agent();
    let agent = test_agent_with("/repo", store, live, Arc::clone(&none), none);

    let job = agent
        .inner
        .config(&claude(), Access::ReadOnly, "", None, None, None);
    assert!(
        job.unreadable.iter().any(|p| p == "**/AGENTS.md"),
        "{:?}",
        job.unreadable
    );
    assert!(job
        .unreadable
        .iter()
        .any(|p| p == ".github/copilot-instructions.md"));
    let apply = agent
        .inner
        .config(&claude(), Access::Edit, "", None, None, None);
    assert!(
        apply.unreadable.is_empty(),
        "an apply pass may read the guidelines it applies"
    );
}

pub(super) fn question(prompt: &str, finish: Finish) -> JobRequest {
    JobRequest {
        parts: Part::whole(prompt.into()),
        guidelines: None,
        tools: None,
        resume: None,
        finish,
    }
}

pub(super) fn claude() -> Setup {
    Setup {
        login: None,
        runs: RunsOn::Claude(Credential::External),
        model: None,
        effort: None,
        config_dir: None,
    }
}

/// A job whose answer is kept nowhere: an Ask finish with no answer saves nothing.
pub(super) fn unkept() -> Finish {
    Finish::Ask {
        at: Place {
            path: "a.ts".into(),
            side: Side::Additions,
            start: 1,
            end: 1,
        },
        anchor: Vec::new(),
        question: String::new(),
    }
}

/// The job as it was last announced, once it has ended.
pub(super) async fn ended(heard: &mut broadcast::Receiver<String>) -> Job {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), heard.recv())
            .await
            .unwrap()
            .unwrap();
        let event: Value = serde_json::from_str(&frame).unwrap();
        if event["type"] == "job" && event["job"]["state"] != "running" {
            return serde_json::from_value(event["job"].clone()).unwrap();
        }
    }
}

#[tokio::test]
async fn a_question_streams_its_answer_and_keeps_it_with_the_lines() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let agent = test_agent_with(
        "/scratch/work/claude",
        Arc::clone(&store),
        live,
        replay(CLAUDE_ASK),
        replay(CODEX_ASK),
    );
    let at = Place {
        path: "a.ts".into(),
        side: Side::Additions,
        start: 1,
        end: 2,
    };
    let prompt = "What is 2+2? Answer with just the number.";
    let finish = Finish::Ask {
        at: at.clone(),
        anchor: vec!["x".into()],
        question: prompt.into(),
    };
    let started = agent
        .run_job(question(prompt, finish), Ok(claude()))
        .unwrap();
    assert_eq!(started.state, RunState::Running);
    assert!(
        agent
            .run_job(question("again", unkept()), Ok(claude()))
            .is_err(),
        "one job at a time"
    );

    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Done, "{:?}", job.error);
    assert_eq!(job.answer, "4");
    assert_eq!(
        job.session_id.as_deref(),
        Some("b0a25cab-e39d-4cf7-a5b4-c6b68df366fc")
    );
    assert!(agent.job().is_none());
    assert!(
        agent.replay().is_empty(),
        "nothing is replayed once the job is over"
    );

    let asks = store.asks().unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].turns[0].answer, "4");
    assert_eq!(
        asks[0].session_id.as_deref(),
        Some("b0a25cab-e39d-4cf7-a5b4-c6b68df366fc")
    );
}

/// The keychain, in memory, for the licence.
#[derive(Default)]
struct NoKeychain(std::sync::Mutex<std::collections::HashMap<String, String>>);

impl nit_app::license::Secrets for NoKeychain {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        let mut m = self.0.lock().unwrap();
        match value {
            Some(v) => m.insert(name.into(), v.into()),
            None => m.remove(name),
        };
        Ok(())
    }
}

#[tokio::test]
async fn ai_asks_the_licence_and_a_job_running_when_it_locks_finishes() {
    use std::sync::atomic::{AtomicI64, Ordering};
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let clock = Arc::new(AtomicI64::new(1_800_000_000_000));
    let c = Arc::clone(&clock);
    let license = Arc::new(License::with(
        Arc::clone(&store),
        Arc::new(NoKeychain::default()),
        nit_app::license::Products {
            // No key here: Dodo is never asked.
            base: "http://127.0.0.1:9".into(),
            year: String::new(),
            lifetime: String::new(),
            shared: String::new(),
            released_at: None,
            local: false,
        },
        Box::new(move || c.load(Ordering::SeqCst)),
    ));
    let (live, mut heard) = broadcast::channel(256);
    let agent = Agent::with_drivers(
        Path::new("/scratch/work/claude"),
        "p",
        store,
        live,
        (
            Box::new(ClaudeDriver::with_spawner(replay(CLAUDE_ASK))),
            Box::new(CodexDriver::with_spawner(replay(CODEX_ASK))),
        ),
        |_| {},
        Arc::clone(&license),
    );
    let prompt = "What is 2+2? Answer with just the number.";
    // Without a key, AI is locked from the first ask.
    let refused = agent
        .run_job(question(prompt, unkept()), Ok(claude()))
        .unwrap_err();
    assert!(
        matches!(refused, NotStarted::Locked(Locked::NoKey)),
        "{refused:?}"
    );
    // So is starting the other agent to ask what it offers.
    assert_eq!(
        agent_choices(agent.license(), dir.path(), None)
            .await
            .unwrap_err(),
        NotStarted::Locked(Locked::NoKey)
    );
    // So are the tools of nit mcp, and only those.
    let standing = agent.standing_tools().to_owned();
    assert_eq!(agent.tools_locked(&standing), Some(Locked::NoKey));
    assert_eq!(agent.tools_locked("a job's token"), None);
    // With a key Dodo vouched for, the job starts.
    license.grant_for_tests();
    assert_eq!(agent.tools_locked(&standing), None);
    agent
        .run_job(question(prompt, unkept()), Ok(claude()))
        .unwrap();
    assert!(matches!(
        license.edition(),
        nit_app::license::Edition::Pro(nit_app::license::ProReason::Key { .. })
    ));
    // Pro runs out while the job runs (no word from Dodo for 14 days): the job still finishes.
    clock.fetch_add(15 * DAY, Ordering::SeqCst);
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Done, "{:?}", job.error);
    // The next one is refused, with the reason the page shows.
    let refused = agent
        .run_job(question(prompt, unkept()), Ok(claude()))
        .unwrap_err();
    assert!(
        matches!(refused, NotStarted::Locked(Locked::Offline { .. })),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("for 14 days"));
}

/// The recorded answer is not a reading order: it is read and checked, not streamed.
#[tokio::test]
async fn a_codex_job_checks_its_structured_answer_and_keeps_a_marked_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let as_guide = sent_as(CODEX_ASK, |method, params| match method {
        "thread/start" => params["developerInstructions"] = guide::GUIDE_INSTRUCTIONS.into(),
        "turn/start" => params["outputSchema"] = guide::guide_schema(),
        _ => {}
    });
    let agent = test_agent_with(
        "/scratch/work/codex",
        store,
        live,
        replay(CLAUDE_ASK),
        replay(as_guide),
    );
    let guide = Finish::Guide {
        patch: Arc::new(String::new()),
        key: "guide:test".into(),
    };
    let request = question("What is 2+2? Answer with just the number.", guide);
    let codex = Setup {
        runs: RunsOn::Codex(Credential::External),
        ..claude()
    };
    agent.run_job(request, Ok(codex)).unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Failed);
    assert!(
        job.error
            .as_deref()
            .is_some_and(|e| e.starts_with("The answer wasn't in the shape nit asked for")),
        "{:?}",
        job.error
    );
    assert_eq!(
        job.session_id.as_deref(),
        Some("codex-01a1df5b-a570-7323-9063-9b2650f6e0e8")
    );
    assert_eq!(job.answer, "", "a structured job does not stream");
}

/// A job that breaks instead of ending still gives the slot back: "AI is already working"
/// is not said for good, and the review can be idle again.
#[tokio::test]
async fn a_job_that_breaks_gives_the_slot_back_and_says_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let broken: Spawner = Arc::new(|_| panic!("the agent's driver broke"));
    let agent = test_agent_with("/repo", store, live, Arc::clone(&broken), broken);
    agent
        .run_job(question("hi", unkept()), Ok(claude()))
        .unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Failed);
    assert_eq!(job.error.as_deref(), Some(BROKE));
    assert!(!agent.busy());
    assert!(agent.job().is_none());
    // The next one starts.
    assert!(agent
        .run_job(question("again", unkept()), Err("no setup".into()))
        .is_ok());
}

/// nit stopping under a job (an update, a restart) stopped it: nothing of nit's broke.
#[test]
fn a_job_let_go_as_nit_stops_is_stopped_and_not_failed() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (live, mut heard) = broadcast::channel(256);
    let agent = runtime.block_on(async {
        let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
        let agent = test_agent_with(
            "/scratch/work/claude",
            store,
            live,
            replay(CLAUDE_INTERRUPT),
            replay(CODEX_ASK),
        );
        agent
            .run_job(
                question("Count from 1 to 400, one number per line.", unkept()),
                Ok(claude()),
            )
            .unwrap();
        // Running, and told nothing: its answer goes on.
        while !heard.recv().await.unwrap().contains(r#""type":"delta""#) {}
        agent
    });
    runtime.shutdown_timeout(Duration::from_secs(2));
    assert!(!agent.busy());
    let mut last = None;
    while let Ok(frame) = heard.try_recv() {
        let event: Value = serde_json::from_str(&frame).unwrap();
        if event["type"] == "job" {
            last = Some(event["job"].clone());
        }
    }
    let job = last.unwrap();
    assert_eq!(job["state"], "stopped", "{job}");
    assert!(job["error"].is_null(), "{job}");
}

#[tokio::test]
async fn stop_ends_a_job_as_stopped_and_a_setup_failure_is_the_jobs_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::at(&dir.path().join("nit.db"), "p:b").unwrap());
    let (live, mut heard) = broadcast::channel(256);
    let agent = test_agent_with(
        "/scratch/work/claude",
        store,
        live,
        replay(CLAUDE_INTERRUPT),
        replay(CODEX_ASK),
    );
    agent
        .run_job(
            question("Count from 1 to 400, one number per line.", unkept()),
            Ok(claude()),
        )
        .unwrap();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), heard.recv())
            .await
            .unwrap()
            .unwrap();
        if frame.contains(r#""type":"delta""#) {
            break;
        }
    }
    assert!(
        !agent.replay().is_empty(),
        "a page connecting now hears what happened so far"
    );
    agent.stop();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Stopped);
    assert_eq!(job.error, None);

    agent
        .run_job(
            question("hi", unkept()),
            Err("Settings → AI is set to sign in with an API key, but none is saved.".into()),
        )
        .unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Failed);
    assert_eq!(job.needs, None);
    assert!(job.error.unwrap().contains("none is saved"));

    // What a failure needs from you comes with it, whatever its words say.
    let sign_in = Failed {
        text: "Sign in again, please.".into(),
        needs: Some(nit_app::types::Needs::CodexSignIn),
    };
    agent
        .run_job(question("hi", unkept()), Err(sign_in))
        .unwrap();
    let job = ended(&mut heard).await;
    assert_eq!(job.state, RunState::Failed);
    assert_eq!(job.needs, Some(nit_app::types::Needs::CodexSignIn));
}
