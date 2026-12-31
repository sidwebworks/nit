//! The tool loop against a stand-in server that plays both a provider's API (scripted streams:
//! Anthropic's, or `OpenAI`'s chat API) and the job's MCP endpoint: no model is called.

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::agent::{Credential, Effort};

const KEY: &str = "sk-ant-test-key";

/// What the stand-in was sent: path, headers (lower-case) and body.
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// A server answering `/mcp` with `tools`, and anything else with `answers` in turn (status,
/// body).
async fn stand(answers: Vec<(u16, String)>, tools: fn(&Value) -> Value) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let answers = Arc::new(Mutex::new(answers.into_iter()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (log, answers) = (Arc::clone(&log), Arc::clone(&answers));
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                let (head, body) = loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).to_string();
                    if let Some(at) = text.find("\r\n\r\n") {
                        let head = text[..at].to_lowercase();
                        let length: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map_or(0, |n| n.trim().parse().unwrap());
                        if raw.len() >= at + 4 + length {
                            break (head, raw[at + 4..at + 4 + length].to_vec());
                        }
                    }
                };
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                log.lock()
                    .unwrap()
                    .push((path.clone(), head.clone(), body.clone()));
                let (status, kind, text) = if path == "/mcp" {
                    let reply = json!({"jsonrpc": "2.0", "id": body["id"], "result": tools(&body)});
                    (200, "application/json", reply.to_string())
                } else {
                    let (status, text) = answers.lock().unwrap().next().unwrap();
                    let kind = if status == 200 {
                        "text/event-stream"
                    } else {
                        "application/json"
                    };
                    (status, kind, text)
                };
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    (url, seen)
}

/// A stream of these events, as the API writes it.
fn sse(events: &[Value]) -> (u16, String) {
    let mut text = String::new();
    for e in events {
        let kind = e["type"].as_str().unwrap();
        let _ = write!(text, "event: {kind}\ndata: {e}\n\n");
    }
    (200, text)
}

fn start(id: &str) -> Value {
    json!({"type": "message_start", "message": {"id": id, "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 3}}})
}

fn end(stop: &str) -> [Value; 2] {
    [
        json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 7}}),
        json!({"type": "message_stop"}),
    ]
}

fn tool_use(index: u64, id: &str, name: &str, input: &[&str]) -> Vec<Value> {
    let mut out = vec![
        json!({"type": "content_block_start", "index": index, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
    ];
    for part in input {
        out.push(json!({"type": "content_block_delta", "index": index, "delta": {"type": "input_json_delta", "partial_json": part}}));
    }
    out.push(json!({"type": "content_block_stop", "index": index}));
    out
}

fn text(index: u64, parts: &[&str]) -> Vec<Value> {
    let mut out = vec![
        json!({"type": "content_block_start", "index": index, "content_block": {"type": "text", "text": ""}}),
    ];
    for part in parts {
        out.push(json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": part}}));
    }
    out.push(json!({"type": "content_block_stop", "index": index}));
    out
}

fn nit_tools(call: &Value) -> Value {
    match call["method"].as_str().unwrap() {
        "tools/list" => json!({"tools": [
            {"name": "read", "description": "Read lines", "inputSchema": {"type": "object", "properties": {"at": {"type": "string"}}}},
            {"name": "review", "description": "Not this job's", "inputSchema": {"type": "object"}},
        ]}),
        "tools/call" => {
            json!({"content": [{"type": "text", "text": format!("1  fn pay() // {}", call["params"]["arguments"]["at"])}]})
        }
        _ => json!({}),
    }
}

fn config(url: &str, access: Access, output: Option<Value>) -> SessionConfig {
    SessionConfig {
        cwd: std::env::temp_dir(),
        access,
        instructions: "Review it.".into(),
        tools: Some(crate::ToolServer {
            url: format!("{url}/mcp"),
            token: "job-token".into(),
            names: vec!["read".into()],
        }),
        model: Some("sonnet".into()),
        effort: Some(Effort::Low),
        credential: Credential::External,
        config_dir: None,
        resume: None,
        output,
        unreadable: Vec::new(),
    }
}

fn driver(kind: Kind, url: &str) -> ApiDriver {
    let provider = Provider {
        kind,
        base: Some(format!("{url}/v1")),
        key: Some(KEY.into()),
    };
    ApiDriver::new(provider, reqwest::Client::new())
}

fn anthropic(url: &str) -> ApiDriver {
    driver(Kind::Anthropic, url)
}

/// Every event of the turn, answering edits with `decide`.
async fn turn(
    session: &mut Box<dyn AgentSession>,
    prompt: &str,
    decide: impl Fn(&str) -> Decision,
) -> Vec<AgentEvent> {
    session
        .prompt(Turn {
            text: prompt.into(),
        })
        .await
        .unwrap();
    let mut events = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), session.events().recv())
            .await
            .unwrap()
            .unwrap();
        if let AgentEvent::Request(r) = &event {
            session
                .respond(r.id.clone(), decide(&r.resources[0]))
                .await
                .unwrap();
        }
        let done = matches!(event, AgentEvent::Done(_));
        events.push(event);
        if done {
            return events;
        }
    }
}

fn outcome_of(events: &[AgentEvent]) -> &Outcome {
    match events.last() {
        Some(AgentEvent::Done(o)) => o,
        other => panic!("no Done: {other:?}"),
    }
}

/// The system prompt and the newest message are cache breakpoints in every request, so each
/// step reads the conversation before it from cache; the cache's tokens reach the Usage event.
fn cached(asked: &[&(String, String, Value)], events: &[AgentEvent]) {
    let marked = |block: &Value| block["cache_control"] == json!({"type": "ephemeral"});
    for (_, _, request) in asked {
        assert!(marked(&request["system"][0]), "{}", request["system"]);
        let newest = request["messages"].as_array().unwrap().last().unwrap();
        assert!(
            marked(newest["content"].as_array().unwrap().last().unwrap()),
            "{newest}"
        );
    }
    let (_, _, again) = asked[1];
    // The step before's newest message is read from cache now: still a breakpoint.
    assert!(marked(
        again["messages"][0]["content"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
    ));
    let breakpoints = again.to_string().matches("cache_control").count();
    assert!(breakpoints <= 4, "{breakpoints} breakpoints");
    let usage: Vec<&Usage> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Usage(u) => Some(u),
            _ => None,
        })
        .collect();
    assert_eq!(
        usage[0],
        &Usage {
            input_tokens: 18,
            output_tokens: 7,
            cache_read_tokens: 5,
            cache_write_tokens: 3
        }
    );
}

/// A co-review's shape: nit's tool called and its answer sent back, the thinking sent back as
/// it came (signature and all), and the final text read as the JSON the schema asked for.
#[tokio::test]
async fn a_tool_call_goes_to_nits_tools_and_the_answer_is_the_json_asked_for() {
    let first: Vec<Value> = [
        vec![start("msg_1")],
        vec![
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Look at pay."}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
            json!({"type": "content_block_stop", "index": 0}),
        ],
        tool_use(1, "toolu_1", "read", &["{\"at\": ", "\"src/pay.ts:1\"}"]),
        end("tool_use").to_vec(),
    ]
    .concat();
    let second: Vec<Value> = [
        vec![start("msg_2")],
        text(0, &["{\"findings\": ", "[]}"]),
        end("end_turn").to_vec(),
    ]
    .concat();
    let (url, seen) = stand(vec![sse(&first), sse(&second)], nit_tools).await;
    let schema = json!({"type": "object", "properties": {"findings": {"type": "array"}}});
    let mut session = anthropic(&url)
        .open(config(&url, Access::ReadOnly, Some(schema.clone())))
        .await
        .unwrap();
    let events = turn(&mut session, "Review this change.", |_| Decision::Reject).await;

    let outcome = outcome_of(&events);
    assert_eq!(outcome.status, Status::Done, "{:?}", outcome.failure);
    assert_eq!(outcome.structured, Some(json!({"findings": []})));
    let tools: Vec<(String, Status)> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Item(Item {
                kind: ItemKind::Tool { name, target },
                status,
                ..
            }) => Some((format!("{name} {target}"), *status)),
            _ => None,
        })
        .collect();
    assert_eq!(
        tools,
        [
            ("read src/pay.ts:1".to_owned(), Status::Running),
            ("read src/pay.ts:1".to_owned(), Status::Done)
        ]
    );

    let seen = seen.lock().unwrap();
    let asked: Vec<&(String, String, Value)> =
        seen.iter().filter(|(p, ..)| p == "/v1/messages").collect();
    assert_eq!(asked.len(), 2);
    let (_, head, body) = asked[0];
    assert_eq!(asked[0].0, "/v1/messages");
    assert!(head.contains(&format!("x-api-key: {KEY}")), "{head}");
    assert!(head.contains("anthropic-version: "));
    assert_eq!(body["model"], "claude-sonnet-5-5");
    assert_eq!(body["output_config"]["effort"], "low");
    let format = &body["output_config"]["format"];
    assert_eq!(format["schema"]["properties"], schema["properties"]);
    let offered: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(offered, ["read"], "only the tools this job is allowed");
    cached(&asked, &events);
    let (_, _, again) = asked[1];
    let thinking = &again["messages"][1]["content"][0];
    assert_eq!(
        (&thinking["thinking"], &thinking["signature"]),
        (&json!("Look at pay."), &json!("sig"))
    );
    assert_eq!(
        again["messages"][1]["content"][1]["input"],
        json!({"at": "src/pay.ts:1"})
    );
    let result = &again["messages"][2]["content"][0];
    assert_eq!(result["tool_use_id"], "toolu_1");
    assert_eq!(result["content"], "1  fn pay() // \"src/pay.ts:1\"");
    // The job's own token reaches nit's tools; the API key reaches only the API.
    let mcp = seen.iter().find(|(p, ..)| p == "/mcp").unwrap();
    assert!(mcp.1.contains("authorization: bearer job-token"));
    assert!(!mcp.1.contains(KEY));
    assert!(!format!("{events:?}").contains(KEY));
}

/// An apply pass: each edit is asked of nit, a refused one changes nothing, and the model is
/// told why.
#[tokio::test]
async fn an_edit_is_made_only_when_nit_says_yes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ts"), "let x = 1;\n").unwrap();
    std::fs::write(dir.path().join("b.ts"), "let x = 1;\n").unwrap();
    let edit = |path: &str| {
        format!("{{\"path\": \"{path}\", \"old_string\": \"x = 1\", \"new_string\": \"x = 2\"}}")
    };
    let (a, b) = (edit("a.ts"), edit("b.ts"));
    let first: Vec<Value> = [
        vec![start("msg_1")],
        tool_use(0, "toolu_a", "edit_file", &[&a]),
        tool_use(1, "toolu_b", "edit_file", &[&b]),
        end("tool_use").to_vec(),
    ]
    .concat();
    let second: Vec<Value> = [
        vec![start("msg_2")],
        text(0, &["Done."]),
        end("end_turn").to_vec(),
    ]
    .concat();
    let (url, seen) = stand(vec![sse(&first), sse(&second)], nit_tools).await;
    let mut config = config(&url, Access::Edit, None);
    config.cwd = dir.path().to_path_buf();
    config.tools = None;
    let mut session = anthropic(&url).open(config).await.unwrap();
    let events = turn(&mut session, "Apply these.", |path| {
        if path.ends_with("a.ts") {
            Decision::Once
        } else {
            Decision::Reject
        }
    })
    .await;

    assert_eq!(outcome_of(&events).status, Status::Done);
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("a.ts"), "let x = 2;\n");
    assert_eq!(
        read("b.ts"),
        "let x = 1;\n",
        "a refused edit changes nothing"
    );
    let seen = seen.lock().unwrap();
    let results = &seen.last().unwrap().2["messages"][2]["content"];
    assert_eq!(results[0]["content"], "Edited a.ts.");
    let refused = results[1]["content"].as_str().unwrap();
    assert!(
        refused.starts_with("Error: nit refused to change b.ts"),
        "{refused}"
    );
    let asked: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Request(r) => Some(r.action.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(asked, ["Edit", "Edit"]);
}

#[tokio::test]
async fn a_refused_key_is_an_auth_failure_in_the_apis_words_without_the_key() {
    let refusal = json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}});
    let (url, _) = stand(vec![(401, refusal.to_string())], nit_tools).await;
    let mut session = anthropic(&url)
        .open(config(&url, Access::ReadOnly, None))
        .await
        .unwrap();
    let events = turn(&mut session, "Hi", |_| Decision::Reject).await;
    let failure = outcome_of(&events).failure.clone().unwrap();
    assert_eq!(failure.class, FailureClass::Auth);
    assert_eq!(failure.message, "invalid x-api-key");
    assert!(!format!("{events:?}").contains(KEY));
}

/// A busy API is tried again, after the wait it asked for.
#[tokio::test]
async fn a_busy_api_is_tried_again() {
    let busy =
        json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
    let answer: Vec<Value> = [
        vec![start("msg_1")],
        text(0, &["Fine."]),
        end("end_turn").to_vec(),
    ]
    .concat();
    let (url, seen) = stand(vec![(529, busy.to_string()), sse(&answer)], nit_tools).await;
    let mut session = anthropic(&url)
        .open(config(&url, Access::ReadOnly, None))
        .await
        .unwrap();
    let events = turn(&mut session, "Hi", |_| Decision::Reject).await;
    assert_eq!(outcome_of(&events).status, Status::Done, "{events:?}");
    let asked = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, ..)| p != "/mcp")
        .count();
    assert_eq!(asked, 2);
}

/// `OpenAI`'s chat API, as `OpenAI`, `OpenRouter`, Ollama and LM Studio speak it.
fn chunks(events: &[Value]) -> (u16, String) {
    let mut text = String::new();
    for e in events {
        let _ = write!(text, "data: {e}\n\n");
    }
    text.push_str("data: [DONE]\n\n");
    (200, text)
}

fn delta(delta: &Value, finish: Option<&str>) -> Value {
    json!({"id": "c1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
}

/// Any key type runs the same turn: a tool call to nit's tools, then the JSON asked for. On a
/// server at its own address with no key, nothing is sent for one.
#[tokio::test]
async fn openai_and_a_compatible_server_run_the_same_turn() {
    for (kind, key) in [(Kind::OpenAi, Some(KEY)), (Kind::Compatible, None)] {
        let first = chunks(&[
            delta(
                &json!({"role": "assistant", "tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "read", "arguments": "{\"at\": "}}]}),
                None,
            ),
            delta(
                &json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"src/pay.ts:1\"}"}}]}),
                None,
            ),
            delta(&json!({}), Some("tool_calls")),
        ]);
        let second = chunks(&[
            delta(
                &json!({"role": "assistant", "content": "{\"findings\": "}),
                None,
            ),
            delta(&json!({"content": "[]}"}), None),
            delta(&json!({}), Some("stop")),
        ]);
        let (url, seen) = stand(vec![first, second], nit_tools).await;
        let schema = json!({"type": "object", "properties": {"findings": {"type": "array"}}});
        let provider = Provider {
            kind,
            base: Some(format!("{url}/v1")),
            key: key.map(str::to_owned),
        };
        let mut config = config(&url, Access::ReadOnly, Some(schema));
        config.model = Some("qwen3-coder".into());
        let mut session = ApiDriver::new(provider, reqwest::Client::new())
            .open(config)
            .await
            .unwrap();
        let events = turn(&mut session, "Review this change.", |_| Decision::Reject).await;
        let outcome = outcome_of(&events);
        assert_eq!(
            outcome.status,
            Status::Done,
            "{kind:?}: {:?}",
            outcome.failure
        );
        assert_eq!(outcome.structured, Some(json!({"findings": []})));
        let seen = seen.lock().unwrap();
        let asked: Vec<&(String, String, Value)> =
            seen.iter().filter(|(p, ..)| p != "/mcp").collect();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].0, "/v1/chat/completions");
        assert_eq!(asked[0].2["model"], "qwen3-coder");
        let auth = format!("authorization: bearer {KEY}");
        assert_eq!(
            asked[0].1.contains(&auth),
            key.is_some(),
            "{kind:?}: {}",
            asked[0].1
        );
        let result = asked[1].2["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap();
        assert_eq!(result["tool_call_id"], "call_1");
        assert_eq!(result["content"], "1  fn pay() // \"src/pay.ts:1\"");
    }
}

#[tokio::test]
async fn without_a_model_a_provider_with_no_default_does_not_open() {
    let mut config = config("http://127.0.0.1:9", Access::ReadOnly, None);
    config.model = None;
    let refused = driver(Kind::Compatible, "http://127.0.0.1:9")
        .open(config)
        .await
        .err()
        .unwrap();
    assert!(refused.to_string().contains("Name the model"), "{refused}");
}

#[test]
fn settings_names_are_the_apis_model_ids() {
    let id = |kind, name| model_id(kind, name);
    assert_eq!(
        id(Kind::Anthropic, None).as_deref(),
        Some("claude-opus-5-5")
    );
    assert_eq!(
        id(Kind::Anthropic, Some("default")).as_deref(),
        Some("claude-opus-5-5")
    );
    assert_eq!(
        id(Kind::Anthropic, Some("haiku")).as_deref(),
        Some("claude-haiku-5-5")
    );
    assert_eq!(
        id(Kind::Anthropic, Some("claude-sonnet-5-5")).as_deref(),
        Some("claude-sonnet-5-5")
    );
    assert_eq!(id(Kind::OpenAi, Some("")), None);
    assert_eq!(
        id(Kind::Compatible, Some("qwen3-coder")).as_deref(),
        Some("qwen3-coder")
    );
}

#[tokio::test]
async fn a_providers_models_are_asked_of_it_on_the_key_and_listed_as_it_names_them() {
    let on = |kind, url: &str| Provider {
        kind,
        base: Some(format!("{url}/v1")),
        key: Some(KEY.into()),
    };
    let http = reqwest::Client::new();
    // Anthropic: a name beside each id, in the order it gives.
    let list = json!({"data": [
        {"type": "model", "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5"},
        {"type": "model", "id": "claude-haiku-5-5", "display_name": "Claude Haiku 5.5"},
    ], "has_more": false});
    let (url, seen) = stand(vec![(200, list.to_string())], nit_tools).await;
    let listed = models(&on(Kind::Anthropic, &url), &http).await.unwrap();
    let pairs: Vec<_> = listed
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("claude-opus-5-5", "Claude Opus 5.5"),
            ("claude-haiku-5-5", "Claude Haiku 5.5")
        ]
    );
    {
        let seen = seen.lock().unwrap();
        assert!(seen[0].0.starts_with("/v1/models"), "{}", seen[0].0);
        assert!(seen[0].1.contains(&format!("x-api-key: {KEY}")));
        assert!(seen[0].1.contains("anthropic-version: 2023-06-01"));
    }
    // OpenAI's chat API, and a server that speaks it: ids alone, the newest first.
    let list = json!({"data": [{"id": "older", "created": 1}, {"id": "newer", "created": 9}]});
    let (url, seen) = stand(vec![(200, list.to_string())], nit_tools).await;
    let listed = models(&on(Kind::OpenAi, &url), &http).await.unwrap();
    let ids: Vec<_> = listed.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["newer", "older"]);
    assert!(seen.lock().unwrap()[0]
        .1
        .contains(&format!("authorization: bearer {KEY}")));
    // A refused key is said in the provider's words, without the key.
    let refusal = json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}});
    let (url, _) = stand(vec![(401, refusal.to_string())], nit_tools).await;
    let why = models(&on(Kind::Anthropic, &url), &http).await.unwrap_err();
    assert!(
        why.contains("invalid x-api-key") && !why.contains(KEY),
        "{why}"
    );
}
