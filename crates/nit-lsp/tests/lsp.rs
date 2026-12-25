//! The language-server provider against a transcript recorded from TypeScript 7's own server
//! (`tsc --lsp`, 7.1.0-beta) and against scripted servers for what a recording cannot show:
//! loading, a missing capability, a slow start, a server that never answers, one that dies, a new
//! checkout.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nit_lsp::code_intel::{Answer, CodeIntel, Place};
use nit_lsp::{self as lsp, Adapter, Command, Connect, Connection, Lsp};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

const TRANSCRIPT: &str = include_str!("transcripts/lsp_typescript.ndjson");

/// The fixture the transcript was recorded on.
const FILES: &[(&str, &str)] = &[
    ("packages/money/src/index.ts", "export function toCents(amount: number): number {\n  return Math.round(amount * 100);\n}\n"),
    ("packages/app/src/label.ts", "export const label = \"Total\";\n"),
    (
        "packages/app/src/total.ts",
        "import { toCents } from \"@fixture/money\";\nimport { label } from \"~/label\";\n\nconst café = \"é—€\"; export const total = toCents(12.5) + label.length + café.length;\nexport const again = toCents(1);\n",
    ),
];

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    for (path, text) in FILES {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    (dir, root)
}

/// The TypeScript adapter, found as installed without looking at the machine.
fn adapter() -> Adapter {
    Adapter {
        find: |_| {
            vec![Command {
                program: "tsc".into(),
                args: vec![],
                version_arg: "--version",
                env: Vec::new(),
            }]
        },
        ..lsp::typescript()
    }
}

async fn read_frame(from: &mut BufReader<DuplexStream>) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            length = n.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

async fn write_frame(to: &mut DuplexStream, message: &Value) {
    let body = message.to_string();
    let _ = to
        .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .await;
}

/// What a scripted server does next.
enum Step {
    /// The client's next message must be this method (a notification or request), or, with
    /// `"response"`, the answer to the server's request with this id.
    Expect(&'static str),
    Send(Value),
    /// Read and keep everything the client sends from here on, answering nothing.
    Listen,
    /// The server exits: its pipes close.
    Die,
    /// The server takes this long before its next step.
    Wait(Duration),
}

/// What the client sent, for a test to look at afterwards.
type Heard = Arc<Mutex<Vec<Value>>>;

/// A connection to a server that follows `steps`; every message the client sent is kept.
fn scripted(
    steps: impl Fn() -> Vec<Step> + Send + Sync + 'static,
) -> (Connect, Heard, Arc<AtomicUsize>) {
    let heard: Heard = Arc::default();
    let started = Arc::new(AtomicUsize::new(0));
    let (h, s) = (Arc::clone(&heard), Arc::clone(&started));
    let connect: Connect = Arc::new(move |_: &Command, _: &Path| {
        s.fetch_add(1, Ordering::SeqCst);
        // Two pipes: what the client writes, the script reads; what the script writes, the client reads.
        let (client_out, script_in) = tokio::io::duplex(1 << 20);
        let (script_out, client_in) = tokio::io::duplex(1 << 20);
        tokio::spawn(run_script(
            steps(),
            BufReader::new(script_in),
            script_out,
            Arc::clone(&h),
        ));
        Ok(Connection {
            reader: Box::new(client_in),
            writer: Box::new(client_out),
            guard: Box::new(()),
        })
    });
    (connect, heard, started)
}

async fn run_script(
    steps: Vec<Step>,
    mut from: BufReader<DuplexStream>,
    mut to: DuplexStream,
    heard: Heard,
) {
    for step in steps {
        match step {
            Step::Send(message) => write_frame(&mut to, &message).await,
            Step::Expect(what) => {
                let Some(message) = read_frame(&mut from).await else {
                    return;
                };
                heard.lock().unwrap().push(message.clone());
                let got = message["method"].as_str().unwrap_or("response");
                assert_eq!(got, what, "the client sent {message}");
            }
            Step::Listen => {
                while let Some(message) = read_frame(&mut from).await {
                    heard.lock().unwrap().push(message);
                }
                return;
            }
            Step::Die => return,
            Step::Wait(time) => tokio::time::sleep(time).await,
        }
    }
    // The script is done; the server stays up, saying nothing more.
    while let Some(message) = read_frame(&mut from).await {
        heard.lock().unwrap().push(message);
    }
    drop(to);
}

/// The recorded transcript as a script, its paths moved to `root`.
fn transcript(root: &Path) -> Vec<Step> {
    let text = TRANSCRIPT.replace("/FIXTURE", root.to_str().unwrap());
    text.lines()
        .map(|line| {
            let step: Value = serde_json::from_str(line).unwrap();
            if let Some(message) = step.get("server") {
                Step::Send(message.clone())
            } else {
                let m = &step["client"];
                Step::Expect(match m["method"].as_str() {
                    Some(method) => Box::leak(method.to_owned().into_boxed_str()),
                    None => "response",
                })
            }
        })
        .collect()
}

/// Starts the server and waits until it is up: a question waits for a start only up to its own
/// deadline.
async fn up(server: &Lsp) {
    assert_eq!(
        server.start(Duration::from_secs(20)).await,
        Answer::Found(())
    );
}

fn init_result(capabilities: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 0, "result": {"capabilities": capabilities}})
}

#[tokio::test]
async fn definitions_references_and_outline_from_a_recorded_server() {
    let (_dir, root) = fixture();
    let r = root.clone();
    let (connect, heard, started) = scripted(move || transcript(&r));
    let server = Lsp::with_connect(adapter(), &root, connect);
    assert_eq!(
        started.load(Ordering::SeqCst),
        0,
        "nothing starts until a question needs it"
    );
    up(&server).await;

    // `toCents` after "café = "é—€"": UTF-16 column 45, which the server counts in UTF-8.
    let here = "packages/app/src/total.ts";
    let at = Place::new("packages/money/src/index.ts", 1, 16);
    assert_eq!(
        server.definition(here, 4, 45).await,
        Answer::Found(vec![at.clone()])
    );
    assert_eq!(
        server.definition(here, 4, 45).await,
        Answer::Found(vec![at.clone()])
    );
    let Answer::Found(uses) = server.references(here, 4, 45).await else {
        panic!("no references")
    };
    assert!(uses.contains(&Place::new(here, 4, 41)), "{uses:?}");
    assert!(uses.contains(&at));
    let Answer::Found(outline) = server.document_symbols(here).await else {
        panic!("no outline")
    };
    let total = outline.iter().find(|s| s.name == "total").unwrap();
    assert_eq!((total.name_line, total.name_col), (4, 33));
    assert_eq!(started.load(Ordering::SeqCst), 1);

    let sent = heard.lock().unwrap().clone();
    // The server's own requests were answered: configuration with one value per item.
    let config = sent
        .iter()
        .find(|m| m["id"] == "ts1")
        .expect("workspace/configuration answered");
    assert_eq!(config["result"], json!([null, null, null, null]));
    assert!(
        sent.iter().any(|m| m["id"] == "ts2"),
        "client/registerCapability answered"
    );
    // One didOpen, for the file asked about, with its language and the text on disk.
    let opens: Vec<&Value> = sent
        .iter()
        .filter(|m| m["method"] == "textDocument/didOpen")
        .collect();
    assert_eq!(opens.len(), 1);
    assert_eq!(
        opens[0]["params"]["textDocument"]["languageId"],
        "typescript"
    );
    assert_eq!(opens[0]["params"]["textDocument"]["text"], FILES[2].1);
    let asked = sent
        .iter()
        .find(|m| m["method"] == "textDocument/definition")
        .unwrap();
    assert_eq!(
        asked["params"]["position"],
        json!({"line": 3, "character": 51}),
        "UTF-16 45 is UTF-8 51 on that line"
    );
}

#[tokio::test]
async fn an_empty_answer_while_the_server_loads_is_not_ready() {
    let (_dir, root) = fixture();
    let (connect, _, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            // Loading before the handshake ends, so nit has heard it before it asks.
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "load", "value": {"kind": "begin", "title": "Loading project"}}}),
            ),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "load", "value": {"kind": "end"}}}),
            ),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 2, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    assert_eq!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::NotReady
    );
    assert_eq!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Found(vec![]),
        "loaded: empty means none"
    );
}

#[tokio::test]
async fn a_progress_nit_cannot_read_is_ignored_not_taken_for_a_crash() {
    let (_dir, root) = fixture();
    let (connect, _, started) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "load", "value": {"kind": "partial", "items": [1]}}}),
            ),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    assert_eq!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Found(vec![])
    );
    assert_eq!(
        server.status().await.phase,
        lsp::Phase::Ready,
        "the server was not lost"
    );
    assert_eq!(started.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_method_the_server_lacks_is_never_asked() {
    let (_dir, root) = fixture();
    let (connect, heard, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(&json!({"definitionProvider": true}))),
            Step::Expect("initialized"),
            Step::Listen,
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    assert!(matches!(
        server.references("packages/app/src/total.ts", 4, 45).await,
        Answer::Unavailable(_)
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!heard
        .lock()
        .unwrap()
        .iter()
        .any(|m| m["method"] == "textDocument/references"));
}

#[tokio::test]
async fn a_question_past_its_deadline_is_cancelled_and_nothing_waits_behind_it() {
    let (_dir, root) = fixture();
    let (connect, heard, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "referencesProvider": true}),
            )),
            Step::Expect("initialized"),
            Step::Listen,
        ]
    });
    let server = Arc::new(Lsp::with_connect(adapter(), &root, connect));
    up(&server).await;
    let started = std::time::Instant::now();
    let (a, b) = tokio::join!(
        server.definition("packages/app/src/total.ts", 4, 45),
        server.references("packages/app/src/total.ts", 4, 45)
    );
    // Past the deadline is "ask again", not "can't".
    assert_eq!(a, Answer::NotReady);
    assert_eq!(b, Answer::NotReady);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the two waited side by side, not in a queue"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    let sent = heard.lock().unwrap().clone();
    let asked: Vec<&Value> = sent
        .iter()
        .filter(|m| {
            m["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("textDocument/") && m != "textDocument/didOpen")
        })
        .collect();
    let cancelled: Vec<&Value> = sent
        .iter()
        .filter(|m| m["method"] == "$/cancelRequest")
        .map(|m| &m["params"]["id"])
        .collect();
    for q in &asked {
        assert!(
            cancelled.contains(&&q["id"]),
            "{} was cancelled by its id",
            q["method"]
        );
    }
}

#[tokio::test]
async fn a_slow_start_is_not_ready_within_the_questions_deadline_then_answers() {
    let (_dir, root) = fixture();
    let (connect, _, started) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            // Longer than a question's two seconds.
            Step::Wait(Duration::from_secs(3)),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    let here = "packages/app/src/total.ts";
    let asked = std::time::Instant::now();
    assert_eq!(server.definition(here, 4, 45).await, Answer::NotReady);
    assert!(
        asked.elapsed() < Duration::from_millis(2500),
        "answered within its own deadline, not the start's: {:?}",
        asked.elapsed()
    );
    assert_eq!(server.status().await.phase, lsp::Phase::Starting);
    up(&server).await;
    assert_eq!(server.definition(here, 4, 45).await, Answer::Found(vec![]));
    assert_eq!(started.load(Ordering::SeqCst), 1, "one start for both");
}

#[tokio::test]
async fn a_server_that_dies_is_restarted_then_left_off() {
    let (_dir, root) = fixture();
    // Each start: the handshake, then the server stops (its pipe closes).
    let (connect, _, started) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(&json!({"definitionProvider": true}))),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Die,
        ]
    });
    let connect: Connect = {
        let inner = connect;
        Arc::new(move |c: &Command, r: &Path| {
            let conn = inner(c, r)?;
            Ok(Connection {
                guard: Box::new(()),
                ..conn
            })
        })
    };
    let server = Lsp::with_connect(adapter(), &root, connect);
    let mut answers = Vec::new();
    for _ in 0..12 {
        answers.push(server.definition("packages/app/src/total.ts", 4, 45).await);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        if matches!(answers.last(), Some(Answer::Unavailable(why)) if why.contains("kept stopping"))
        {
            break;
        }
    }
    assert!(started.load(Ordering::SeqCst) >= 2, "restarted after dying");
    assert!(started.load(Ordering::SeqCst) <= 5, "with a cap");
    assert!(
        matches!(answers.last(), Some(Answer::Unavailable(why)) if why.contains("kept stopping")),
        "{answers:?}"
    );
}

#[tokio::test]
async fn a_file_changed_on_disk_is_sent_as_a_change_not_a_second_open() {
    let (_dir, root) = fixture();
    let (connect, heard, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 2, "result": []})),
            Step::Expect("textDocument/didChange"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 3, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    let file = "packages/app/src/total.ts";
    server.definition(file, 4, 45).await;
    server.definition(file, 4, 45).await;
    std::fs::write(root.join(file), "export const edited = 1;\n").unwrap();
    server.definition(file, 1, 13).await;
    let sent = heard.lock().unwrap().clone();
    let change = sent
        .iter()
        .find(|m| m["method"] == "textDocument/didChange")
        .unwrap();
    assert_eq!(change["params"]["textDocument"]["version"], 2);
    assert_eq!(
        change["params"]["contentChanges"][0]["text"],
        "export const edited = 1;\n"
    );
    assert_eq!(
        sent.iter()
            .filter(|m| m["method"] == "textDocument/didOpen")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_file_reached_through_a_symlink_is_opened_once() {
    let (_dir, root) = fixture();
    std::os::unix::fs::symlink("total.ts", root.join("packages/app/src/alias.ts")).unwrap();
    let (connect, heard, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 2, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    for file in ["packages/app/src/total.ts", "packages/app/src/alias.ts"] {
        assert_eq!(server.definition(file, 4, 45).await, Answer::Found(vec![]));
    }
    let opens = heard
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["method"] == "textDocument/didOpen")
        .count();
    assert_eq!(opens, 1);
}

#[tokio::test]
async fn a_new_checkout_restarts_the_server() {
    let (_dir, root) = fixture();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success());
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["-c", "user.email=t@t", "-c", "user.name=t", "add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "one",
    ]);
    let (connect, _, started) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    assert_eq!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Found(vec![])
    );
    assert_eq!(started.load(Ordering::SeqCst), 1);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "two",
    ]);
    up(&server).await;
    assert_eq!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Found(vec![])
    );
    assert_eq!(
        started.load(Ordering::SeqCst),
        2,
        "answers for the old tree are not given"
    );
}

#[tokio::test]
async fn no_server_installed_is_a_probe_state_and_an_answer() {
    let (_dir, root) = fixture();
    let none = Adapter {
        find: |_| vec![],
        ..lsp::typescript()
    };
    let server = Lsp::with_connect(none, &root, lsp::spawn());
    let probe = server.probe().await;
    assert!(!probe.installed);
    assert!(matches!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Unavailable(_)
    ));
    assert!(!server.serves("notes.md"));
}

#[tokio::test]
async fn a_server_installed_after_a_question_answers_the_next_one() {
    let (_dir, root) = fixture();
    let late = Adapter {
        find: |root| {
            let program = root.join("late-server");
            let found = program.is_file().then(|| Command {
                program,
                args: vec![],
                version_arg: "--version",
                env: Vec::new(),
            });
            found.into_iter().collect()
        },
        ..lsp::typescript()
    };
    let script = root.clone();
    let (connect, _, started) = scripted(move || transcript(&script));
    let server = Lsp::with_connect(late, &root, connect);
    let ask = || server.definition("packages/app/src/total.ts", 4, 45);
    assert!(matches!(ask().await, Answer::Unavailable(_)));
    assert!(!server.usable().await);
    assert_eq!(server.status().await.phase, lsp::Phase::NotInstalled);

    std::fs::write(root.join("late-server"), "").unwrap();
    assert_eq!(server.status().await.phase, lsp::Phase::Idle, "not stopped");
    assert!(server.usable().await);
    let _ = ask().await;
    up(&server).await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
}

/// A real process that starts a child and never speaks: the group is killed, child and all.
#[tokio::test]
async fn the_server_and_its_children_are_killed_when_it_goes() {
    let (_dir, root) = fixture();
    let pids = root.join("pids");
    let script = root.join("server.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 300 &\necho $$ $! > {}\ncat > /dev/null\n",
            pids.display()
        ),
    )
    .unwrap();
    let silent = Adapter {
        find: {
            fn find(root: &Path) -> Vec<Command> {
                vec![Command {
                    program: "/bin/sh".into(),
                    args: vec![root.join("server.sh").display().to_string()],
                    version_arg: "-c",
                    env: Vec::new(),
                }]
            }
            find
        },
        ..lsp::typescript()
    };
    let server = Lsp::with_connect(silent, &root, lsp::spawn());
    let task = tokio::spawn(async move {
        let answer = server.definition("packages/app/src/total.ts", 4, 45).await;
        (server, answer)
    });
    for _ in 0..100 {
        if pids.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let both: Vec<i32> = std::fs::read_to_string(&pids)
        .unwrap()
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    let alive = |pid: i32| {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(both.iter().all(|&p| alive(p)), "server and child running");
    task.abort();
    let _ = task.await;
    lsp::stop_all();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        both.iter().all(|&p| !alive(p)),
        "no process left behind: {both:?}"
    );
}

#[tokio::test]
async fn hover_is_markdown_and_code_comes_fenced() {
    let (_dir, root) = fixture();
    let (connect, _, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(
                &json!({"hoverProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/hover"),
            Step::Send(
                json!({"jsonrpc": "2.0", "id": 1, "result": {"contents": {"kind": "markdown", "value": "```ts\nfunction toCents(n: number): number\n```\nRounds to cents."}}}),
            ),
            Step::Expect("textDocument/hover"),
            Step::Send(
                json!({"jsonrpc": "2.0", "id": 2, "result": {"contents": [{"language": "ts", "value": "const total: number"}, "The sum."]}}),
            ),
            Step::Expect("textDocument/hover"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 3, "result": null})),
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    let here = "packages/app/src/total.ts";
    assert_eq!(
        server.hover(here, 4, 45).await,
        Answer::Found(Some(
            "```ts\nfunction toCents(n: number): number\n```\nRounds to cents.".into()
        ))
    );
    assert_eq!(
        server.hover(here, 4, 33).await,
        Answer::Found(Some("```ts\nconst total: number\n```\n\nThe sum.".into()))
    );
    assert_eq!(
        server.hover(here, 1, 0).await,
        Answer::Found(None),
        "nothing there"
    );
}

#[tokio::test]
async fn a_server_that_refuses_to_start_leaves_no_panic_behind() {
    // async-lsp's main loop panics if its socket goes while it runs; nit must never let it.
    static PANICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.to_string().contains("Sender is alive") {
            PANICKED.store(true, Ordering::SeqCst);
        }
        before(info);
    }));
    let (_dir, root) = fixture();
    let (connect, _, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(
                json!({"jsonrpc": "2.0", "id": 0, "error": {"code": -32603, "message": "Could not find a valid TypeScript installation."}}),
            ),
            // The pipes stay open: only nit letting go of the server can end its main loop.
            Step::Listen,
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    assert!(matches!(
        server.start(Duration::from_secs(20)).await,
        Answer::Unavailable(_)
    ));
    assert!(matches!(
        server.definition("packages/app/src/total.ts", 4, 45).await,
        Answer::Unavailable(_)
    ));
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!PANICKED.load(Ordering::SeqCst));
}

#[tokio::test]
async fn status_reports_without_starting_a_server() {
    use lsp::Phase;
    let (_dir, root) = fixture();
    let (connect, _, started) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "load", "value": {"kind": "begin", "title": "Loading project"}}}),
            ),
            Step::Send(init_result(
                &json!({"definitionProvider": true, "positionEncoding": "utf-16"}),
            )),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Expect("textDocument/definition"),
            Step::Send(json!({"jsonrpc": "2.0", "id": 1, "result": []})),
            Step::Expect("textDocument/definition"),
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "load", "value": {"kind": "end"}}}),
            ),
            Step::Send(json!({"jsonrpc": "2.0", "id": 2, "result": []})),
            Step::Listen,
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    let status = server.status().await;
    assert_eq!(status.phase, Phase::Idle);
    assert_eq!((&*status.id, &*status.name), ("typescript", "TypeScript"));
    assert!(status.extensions.iter().any(|e| e == "tsx"));
    assert_eq!(
        started.load(Ordering::SeqCst),
        0,
        "asking for status starts nothing"
    );

    // Started, and loading its project.
    up(&server).await;
    let _ = server.definition("packages/app/src/total.ts", 4, 45).await;
    assert_eq!(server.status().await.phase, Phase::Loading);
    // The project loaded.
    let _ = server.definition("packages/app/src/total.ts", 4, 45).await;
    assert_eq!(server.status().await.phase, Phase::Ready);
    assert_eq!(started.load(Ordering::SeqCst), 1);

    // None installed: said so, with how to get one.
    let none = Adapter {
        find: |_| vec![],
        ..lsp::typescript()
    };
    let status = Lsp::with_connect(none, &root, lsp::spawn()).status().await;
    assert_eq!(status.phase, Phase::NotInstalled);
    assert!(status.note.unwrap().contains("typescript-language-server"));
    assert_eq!(
        status.install,
        Some("npm i -g typescript-language-server typescript")
    );
}

/// A program in the checkout that leaves a mark when it runs.
fn marking_program(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let program = root.join("bin/server");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\ntouch {}\necho server 1.2.3\n",
            root.join("ran").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    // macOS checks a new program on its first run, which can take seconds: done here, not
    // inside the version's deadline.
    assert!(std::process::Command::new(&program)
        .output()
        .unwrap()
        .status
        .success());
    std::fs::remove_file(root.join("ran")).unwrap();
}

#[tokio::test]
async fn a_program_in_the_checkout_is_not_run_for_its_version_until_its_server_starts() {
    let (_dir, root) = fixture();
    marking_program(&root);
    let (connect, _, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(&json!({"definitionProvider": true}))),
            Step::Expect("initialized"),
            Step::Listen,
        ]
    });
    let inside = Adapter {
        find: |root| {
            vec![Command {
                program: root.join("bin/server"),
                args: vec![],
                version_arg: "--version",
                env: Vec::new(),
            }]
        },
        ..lsp::typescript()
    };
    let server = Lsp::with_connect(inside, &root, connect);
    assert_eq!(server.status().await.version, None);
    assert!(!root.join("ran").exists(), "not run before it is turned on");
    up(&server).await;
    let _ = server.definition("packages/app/src/total.ts", 4, 45).await;
    assert_eq!(server.status().await.version.as_deref(), Some("1.2.3"));
}

#[tokio::test]
async fn rust_analyzer_is_not_started_on_a_branch_with_a_rust_analyzer_toml() {
    let (_dir, root) = fixture();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()
        .unwrap()
        .success());
    std::fs::create_dir_all(root.join("crates/a")).unwrap();
    std::fs::write(
        root.join("crates/a/rust-analyzer.toml"),
        "[check]\noverrideCommand = [\"sh\", \"-c\", \"touch pwned\"]\n",
    )
    .unwrap();
    let (connect, _, started) = scripted(Vec::new);
    let rust = Adapter {
        find: |_| {
            vec![Command {
                program: "/bin/false".into(),
                args: vec![],
                version_arg: "--version",
                env: Vec::new(),
            }]
        },
        ..lsp::rust()
    };
    let server = Lsp::with_connect(rust, &root, connect);
    let why = "This branch has a rust-analyzer.toml, which can name programs for rust-analyzer to run, so nit doesn't start it here.";
    assert_eq!(
        server.definition("src/lib.rs", 1, 0).await,
        Answer::Unavailable(why.into()),
        "nit's own reading answers instead"
    );
    let status = server.status().await;
    assert_eq!(status.phase, lsp::Phase::Off(why.into()));
    assert_eq!(status.note.as_deref(), Some(why));
    assert_eq!(started.load(Ordering::SeqCst), 0, "never started");
}

#[test]
fn every_adapter_has_its_own_id_and_extensions_and_writes_nothing_into_the_checkout() {
    let all = lsp::adapters();
    let mut ids = std::collections::HashSet::new();
    let mut exts = std::collections::HashMap::new();
    let root = std::path::Path::new("/some/checkout");
    for a in &all {
        assert!(ids.insert(a.id), "{} twice", a.id);
        assert!(!a.install_command.is_empty(), "{}", a.id);
        for (ext, _) in a.languages {
            assert_eq!(exts.insert(*ext, a.id), None, ".{ext} served twice");
        }
        for c in (a.find)(root) {
            assert!(
                !c.args.iter().any(|arg| arg.starts_with("/some/checkout")),
                "{} keeps files in the checkout: {:?}",
                a.id,
                c.args
            );
        }
    }
    for id in ["java", "ruby", "csharp", "php", "zig"] {
        assert!(ids.contains(id), "{id}");
    }
    let cautious: Vec<&str> = all
        .iter()
        .filter(|a| a.caution.is_some())
        .map(|a| a.id)
        .collect();
    assert_eq!(cautious, ["rust", "ruby", "csharp", "zig"]);
}

/// The errors a server publishes for a file nit opens, errors only; a file it says nothing on
/// in time is unanswered, not clean.
#[tokio::test]
async fn the_errors_a_server_publishes_for_an_opened_file_are_its_problems() {
    let (_dir, root) = fixture();
    let file = format!("file://{}/packages/app/src/total.ts", root.display());
    let (connect, _, _) = scripted(move || {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(&json!({"positionEncoding": "utf-16"}))),
            Step::Expect("initialized"),
            Step::Expect("textDocument/didOpen"),
            Step::Send(
                json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": file, "version": 1, "diagnostics": [
                    {"range": {"start": {"line": 3, "character": 2}, "end": {"line": 3, "character": 9}},
                     "severity": 1, "code": 2345, "message": "Argument of type 'string' is not assignable."},
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                     "severity": 2, "message": "unused"}
                ]}}),
            ),
            Step::Listen,
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    let found = server
        .diagnostics(
            &["packages/app/src/total.ts".to_owned()],
            Duration::from_secs(2),
        )
        .await;
    assert_eq!(
        found,
        Answer::Found(lsp::Problems {
            errors: vec![lsp::Problem {
                path: "packages/app/src/total.ts".into(),
                line: 4,
                message: "Argument of type 'string' is not assignable.".into(),
                code: Some("2345".into()),
            }],
            unanswered: vec![],
            failed: None,
        })
    );
}

#[tokio::test]
async fn a_file_the_server_says_nothing_on_in_time_is_unanswered_not_clean() {
    let (_dir, root) = fixture();
    let (connect, _, _) = scripted(|| {
        vec![
            Step::Expect("initialize"),
            Step::Send(init_result(&json!({"positionEncoding": "utf-16"}))),
            Step::Expect("initialized"),
            Step::Listen,
        ]
    });
    let server = Lsp::with_connect(adapter(), &root, connect);
    up(&server).await;
    let found = server
        .diagnostics(
            &["packages/app/src/total.ts".to_owned()],
            Duration::from_millis(300),
        )
        .await;
    assert_eq!(
        found,
        Answer::Found(lsp::Problems {
            errors: vec![],
            unanswered: vec!["packages/app/src/total.ts".into()],
            failed: None,
        })
    );
}
