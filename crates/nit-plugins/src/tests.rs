use super::*;

const DEMO: &str = r#"
return nit.plugin({
	name = "demo",
	version = "1.0.0",
	options = {
		{ key = "team", type = "string", default = "CAR" },
		{ key = "token", type = "secret", label = "API key" },
	},
	commands = {
		{ id = "demo.ok", title = "Works", keys = "g d", when = "review", run = function(ctx)
			local api = require("demo.api")
			ctx:log("info", `{api.hello()}: team {ctx.options.team}, token {tostring(ctx.options.token)}`)
			print("printed", 1)
		end },
		{ id = "demo.offline", title = "Offline", run = function() error(nit.error("offline", "Demo didn't answer")) end },
		{ id = "demo.busy", title = "Busy", run = function()
			error(nit.error("rate_limited", "Slow down", { retry_after = 30 }))
		end },
		{ id = "demo.quiet", title = "Quiet", run = function() error(nit.error("cancelled")) end },
		{ id = "demo.bug", title = "Bug", run = function() local t = nil; return t.field end },
		{ id = "demo.bad-kind", title = "Bad kind", run = function() error(nit.error("nope")) end },
		{ id = "demo.spin", title = "Spin", run = function() while true do end end },
		{ id = "demo.swallow", title = "Swallow", run = function()
			while true do pcall(function() while true do end end) end
		end },
		{ id = "demo.wait", title = "Wait", run = function(ctx) ctx:sleep(60) end },
		{ id = "demo.slow", title = "Slow", run = function(ctx)
			ctx:progress(nil, "Halfway")
			ctx:sleep(0.5)
		end },
		{ id = "demo.open", title = "Open", run = function(ctx) ctx:open_url("https://example.com/a") end },
		{ id = "demo.open-file", title = "Open a file", run = function(ctx) ctx:open_url("file:///etc/passwd") end },
		{ id = "demo.escape", title = "Escape", run = function() return require("other.thing") end },
	},
})
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    plugins: Arc<Plugins>,
    seen: Arc<Mutex<Vec<PluginRun>>>,
    opened: Arc<Mutex<Vec<String>>>,
    printed: Arc<Mutex<Vec<String>>>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    write(&root, "demo/plugin.lua", DEMO);
    write(
        &root,
        "demo/api.lua",
        "return { hello = function() return 'hello' end }",
    );
    let opened = Arc::new(Mutex::new(vec![]));
    let (o, printed) = (opened.clone(), Arc::new(Mutex::new(vec![])));
    let p = printed.clone();
    let limits = Limits {
        command: Duration::from_millis(300),
        ..Limits::default()
    };
    let plugins = Plugins::new(
        root.clone(),
        limits,
        move |url| o.lock().unwrap().push(url),
        move |line| p.lock().unwrap().push(line.to_string()),
    );
    Fixture {
        _dir: dir,
        root,
        plugins,
        seen: Arc::default(),
        opened,
        printed,
    }
}

fn write(root: &std::path::Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Fixture {
    fn publish(&self) -> Publish {
        let seen = self.seen.clone();
        Arc::new(move |run: &PluginRun| seen.lock().unwrap().push(run.clone()))
    }

    fn start(&self, command: &str) -> PluginRun {
        self.plugins
            .run(command, "r1", None, self.publish())
            .unwrap()
    }

    /// How the run ended, as the page heard it last.
    async fn ended(&self, run: &PluginRun) -> PluginRun {
        for _ in 0..300 {
            let last = self
                .seen
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|r| r.id == run.id)
                .cloned();
            if let Some(r) = last.filter(|r| r.state != PluginRunState::Running) {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{} didn't end", run.command);
    }

    async fn run(&self, command: &str) -> PluginRun {
        let run = self.start(command);
        self.ended(&run).await
    }

    fn log(&self) -> Vec<String> {
        self.plugins
            .log_of("demo")
            .unwrap()
            .iter()
            .map(|l| {
                format!(
                    "{} {}: {}",
                    l.level,
                    l.command.as_deref().unwrap_or("-"),
                    l.text
                )
            })
            .collect()
    }
}

fn kind(run: &PluginRun) -> Option<PluginFaultKind> {
    run.fault.as_ref().map(|f| f.kind)
}

/// Answers each request whose URL holds a route key with that route's JSON body.
fn serve_json_by_path(
    routes: &'static [(&'static str, &'static str)],
) -> (u16, Arc<Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&seen);
    std::thread::spawn(move || {
        for _ in 0..routes.len() {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = Vec::new();
            let mut chunk = [0_u8; 1024];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&buf).into_owned();
            let body = routes
                .iter()
                .find(|(key, _)| request.contains(key))
                .map_or("[]", |(_, body)| *body);
            captured.lock().unwrap().push(request);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (port, seen)
}

/// Answers one HTTP request with `body` as JSON, returning its port and what was asked.
fn one_json_answer(body: &'static str) -> (u16, Arc<Mutex<String>>) {
    one_answer("200 OK", "", body)
}

/// A server that answers one request with `status`, the `headers` lines and `body`, and keeps
/// the request.
fn one_answer(
    status: &'static str,
    headers: &'static str,
    body: &'static str,
) -> (u16, Arc<Mutex<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&seen);
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + len {
                    break;
                }
            }
        }
        *captured.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let reply = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes());
    });
    (port, seen)
}

/// What the bundled GitHub plugin raises when GitHub answers `status` to resolving a thread, or
/// when it has no `token`.
async fn github_refusal(
    status: &'static str,
    headers: &'static str,
    token: &'static str,
) -> ForgeError {
    let (port, _) = one_answer(status, headers, r#"{"message":"GitHub said no"}"#);
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let api = format!("http://127.0.0.1:{port}/graphql");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!(token));
            map.insert("api".into(), serde_json::json!(api));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: dir.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let input = forge::ResolveThreadInput {
        thread_id: "PRRT_1".into(),
        resolved: true,
    };
    plugins
        .forge::<forge::ResolveThread>("github.com", &input, context)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn listing_plugins_leaves_a_bundled_plugins_call_running() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // GitHub answers after a moment, while the page lists the plugins.
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0_u8; 4096];
            let _ = stream.read(&mut buf);
            std::thread::sleep(Duration::from_millis(400));
            let body = r#"{"data":{}}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let plugins = Arc::new(Plugins::new(
        dir.path().to_path_buf(),
        Limits::default(),
        |_| {},
        |_| {},
    ));
    let api = format!("http://127.0.0.1:{port}/graphql");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!("t"));
            map.insert("api".into(), serde_json::json!(api));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: dir.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let input = forge::ResolveThreadInput {
        thread_id: "PRRT_1".into(),
        resolved: true,
    };
    let call = {
        let plugins = Arc::clone(&plugins);
        tokio::spawn(async move {
            plugins
                .forge::<forge::ResolveThread>("github.com", &input, context)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(plugins.list().is_empty(), "no plugins of yours");
    assert_eq!(call.await.unwrap(), Ok(forge::Done));
}

#[tokio::test]
async fn the_github_core_plugin_says_why_github_refused_by_its_kind() {
    use nit_app::types::PluginFaultKind as K;
    let kind = |e: ForgeError| match e {
        ForgeError::Fault(fault) => (fault.kind, fault.message, fault.retry_at.is_some()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        kind(github_refusal("401 Unauthorized", "", "t").await),
        (K::SignedOut, "GitHub said no".into(), false)
    );
    assert_eq!(
        kind(github_refusal("403 Forbidden", "Retry-After: 30\r\n", "t").await),
        (K::RateLimited, "GitHub said no".into(), true)
    );
    assert_eq!(
        kind(github_refusal("403 Forbidden", "", "t").await).0,
        K::Forbidden
    );
    assert_eq!(
        kind(github_refusal("502 Bad Gateway", "", "t").await).0,
        K::Unavailable
    );
    assert_eq!(
        kind(github_refusal("200 OK", "", "").await),
        (K::SignedOut, "Not signed in to GitHub.".into(), false)
    );
}

#[tokio::test]
async fn the_list_has_each_plugin_and_its_commands() {
    let f = fixture();
    write(
        &f.root,
        "broken/plugin.lua",
        "return nit.plugin({ name = 'broken',, })",
    );
    let list = f.plugins.list();
    assert_eq!(
        list.iter()
            .map(|p| (p.name.as_str(), p.state))
            .collect::<Vec<_>>(),
        [("broken", PluginState::Broken), ("demo", PluginState::On)]
    );
    assert!(list[0]
        .error
        .as_deref()
        .is_some_and(|e| e.starts_with("broken/plugin.lua:1:")));
    let demo = &list[1];
    assert_eq!(
        (demo.label.as_str(), demo.version.as_str()),
        ("Demo", "1.0.0")
    );
    assert_eq!(
        demo.commands[0],
        Command {
            id: "demo.ok".into(),
            title: "Works".into(),
            keys: vec!["g d".into()],
            when: When::Review
        }
    );
}

#[tokio::test]
async fn a_command_runs_with_its_context() {
    let f = fixture();
    let run = f.start("demo.ok");
    assert_eq!(
        (run.state, run.title.as_str(), run.label.as_str()),
        (PluginRunState::Running, "Works", "Demo")
    );
    let ended = f.ended(&run).await;
    assert_eq!((ended.state, ended.fault), (PluginRunState::Done, None));
    let log = f.log();
    assert_eq!(log[0], "info demo.ok: started");
    assert_eq!(
        log[1], "info demo.ok: hello: team CAR, token nil",
        "a secret option never reads as its value"
    );
    assert_eq!(log[2], "info -: printed\t1");
    assert!(log[3].starts_with("info demo.ok: done in "));
}

#[tokio::test]
async fn a_run_joins_the_pages_trace_and_every_line_and_effect_it_has_carries_it() {
    let f = fixture();
    let trace = "4bf92f3577b34da6a3ce929d0e0e4736";
    let run = f
        .plugins
        .run(
            "demo.open",
            "r1",
            Some(&format!("00-{trace}-00f067aa0ba902b7-01")),
            f.publish(),
        )
        .unwrap();
    assert_eq!(run.trace_id, trace);
    f.ended(&run).await;
    let lines = f.plugins.log_of("demo").unwrap();
    let said: Vec<_> = lines
        .iter()
        .map(|l| (l.text.as_str(), l.run.as_deref(), l.trace.as_deref()))
        .collect();
    assert_eq!(said[0], ("started", Some(run.id.as_str()), Some(trace)));
    assert_eq!(
        said[1],
        (
            "opened https://example.com/a",
            Some(run.id.as_str()),
            Some(trace)
        )
    );
    assert!(
        said[2].0.starts_with("done in ") && said[2].2 == Some(trace),
        "{said:?}"
    );

    let other = f.start("demo.ok");
    assert_eq!(
        other.trace_id.len(),
        32,
        "with no traceparent a run starts its own trace"
    );
    assert_ne!(other.trace_id, trace);
    let bad = f.plugins.run(
        "demo.ok",
        "r1",
        Some("00-00000000000000000000000000000000-00f067aa0ba902b7-01"),
        f.publish(),
    );
    assert_ne!(
        bad.unwrap().trace_id,
        "0".repeat(32),
        "an all-zero trace id is invalid in W3C"
    );
}

#[tokio::test]
async fn nit_debug_prints_each_line_with_its_run_and_trace_only_while_it_watches() {
    let f = fixture();
    f.run("demo.open").await;
    assert_eq!(
        *f.printed.lock().unwrap(),
        Vec::<String>::new(),
        "nothing printed until nit --debug asks"
    );

    f.plugins.set_debug(true);
    let trace = "4bf92f3577b34da6a3ce929d0e0e4736";
    let run = f
        .plugins
        .run(
            "demo.open",
            "r1",
            Some(&format!("00-{trace}-00f067aa0ba902b7-01")),
            f.publish(),
        )
        .unwrap();
    f.ended(&run).await;
    let printed = f.printed.lock().unwrap().clone();
    let of = format!(
        "plugin demo info · demo.open · run {} · trace {trace}",
        run.id
    );
    assert_eq!(printed[0], format!("{of} · started"));
    assert_eq!(printed[1], format!("{of} · opened https://example.com/a"));
    f.plugins.debug_line("span Plugins.run");
    assert_eq!(
        f.printed.lock().unwrap().last().unwrap(),
        "span Plugins.run"
    );

    f.plugins.set_debug(false);
    f.plugins.debug_line("unseen");
    assert_ne!(f.printed.lock().unwrap().last().unwrap(), "unseen");
}

#[tokio::test]
async fn a_nit_error_keeps_its_kind_and_isnt_a_crash() {
    let f = fixture();
    for _ in 0..4 {
        let run = f.run("demo.offline").await;
        assert_eq!(
            (run.state, kind(&run)),
            (PluginRunState::Failed, Some(PluginFaultKind::Offline))
        );
        assert_eq!(run.fault.unwrap().message, "Demo didn't answer");
    }
    assert_eq!(
        f.plugins.list()[0].state,
        PluginState::On,
        "being offline isn't the plugin's fault"
    );

    let busy = f.run("demo.busy").await;
    let fault = busy.fault.unwrap();
    assert_eq!(fault.kind, PluginFaultKind::RateLimited);
    let wait = fault.retry_at.unwrap() - now_ms();
    assert!((29_000..=30_000).contains(&wait), "{wait}");

    let quiet = f.run("demo.quiet").await;
    assert_eq!(
        (quiet.state, quiet.fault),
        (PluginRunState::Cancelled, None)
    );

    let bad = f.run("demo.bad-kind").await;
    assert_eq!(kind(&bad), Some(PluginFaultKind::Invalid));
    assert_eq!(
        bad.fault.unwrap().message,
        "nit.error: there's no kind \"nope\""
    );
}

/// `nit.error` takes each fault by the name the page knows it by, and `cancelled`; running too
/// long and being turned off are nit's to say.
#[test]
fn nit_error_takes_the_faults_a_plugin_raises_by_their_names() {
    let fault = |kind| Some(Raised::Fault(kind));
    assert_eq!(raised("not_found"), fault(PluginFaultKind::NotFound));
    assert_eq!(raised("rate_limited"), fault(PluginFaultKind::RateLimited));
    assert_eq!(raised(CANCELLED), Some(Raised::Cancelled));
    assert_eq!(raised("too_long"), None);
    assert_eq!(raised("stopped"), None);
    assert_eq!(fault_kind("nope"), Some(PluginFaultKind::Failed));
}

#[tokio::test]
async fn a_lua_error_is_a_bug_that_says_where() {
    let f = fixture();
    let run = f.run("demo.bug").await;
    assert_eq!(kind(&run), Some(PluginFaultKind::Failed));
    let message = run.fault.unwrap().message;
    assert!(message.starts_with("demo/plugin.lua:20:"), "{message}");
}

#[tokio::test]
async fn three_crashes_in_a_minute_turn_a_plugin_off_until_turned_back_on() {
    let f = fixture();
    assert_eq!(
        kind(&f.run("demo.bug").await),
        Some(PluginFaultKind::Failed)
    );
    assert_eq!(
        kind(&f.run("demo.bug").await),
        Some(PluginFaultKind::Failed)
    );
    let third = f.run("demo.bug").await;
    assert_eq!(kind(&third), Some(PluginFaultKind::Stopped));
    assert_eq!(
        third.fault.unwrap().message,
        "Demo failed 3 times in a minute, so nit turned it off."
    );
    let off = &f.plugins.list()[0];
    assert_eq!(off.state, PluginState::Off);
    assert!(off.off_at.is_some());
    assert_eq!(
        off.error.as_deref(),
        Some("Demo failed 3 times in a minute, so nit turned it off.")
    );

    let refused = f.start("demo.ok");
    assert_eq!(
        (refused.state, kind(&refused)),
        (PluginRunState::Failed, Some(PluginFaultKind::Stopped))
    );

    assert!(f.plugins.turn_on("demo"));
    assert!(!f.plugins.turn_on("demo"), "it's on already");
    assert_eq!(
        (
            f.plugins.list()[0].off_at,
            f.plugins.list()[0].error.clone()
        ),
        (None, None)
    );
    assert_eq!(f.run("demo.ok").await.state, PluginRunState::Done);
    assert!(f
        .log()
        .iter()
        .any(|l| l == "error -: turned off: it failed 3 times in a minute"));
}

#[tokio::test]
async fn a_command_past_its_limit_is_stopped_and_isnt_a_crash() {
    let f = fixture();
    let started = Instant::now();
    let run = f.run("demo.spin").await;
    assert_eq!(kind(&run), Some(PluginFaultKind::TooLong));
    assert_eq!(
        run.fault.unwrap().message,
        "Spin took longer than 0.3 s, so nit stopped it"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );

    let run = f.run("demo.swallow").await;
    assert_eq!(
        kind(&run),
        Some(PluginFaultKind::TooLong),
        "pcall doesn't keep it going"
    );

    let run = f.run("demo.wait").await;
    assert_eq!(
        kind(&run),
        Some(PluginFaultKind::TooLong),
        "nor does waiting"
    );

    assert_eq!(f.plugins.list()[0].state, PluginState::On);
    assert_eq!(
        f.run("demo.ok").await.state,
        PluginRunState::Done,
        "the VM still works"
    );
}

#[tokio::test]
async fn progress_lifts_the_limit_and_reaches_the_page() {
    let f = fixture();
    let run = f.run("demo.slow").await;
    assert_eq!(run.state, PluginRunState::Done);
    let said: Vec<_> = f
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| r.progress.clone())
        .collect();
    assert_eq!(said, ["Halfway"]);
}

#[tokio::test]
async fn closing_the_review_cancels_its_commands() {
    let f = fixture();
    let run = f.start("demo.wait");
    tokio::time::sleep(Duration::from_millis(50)).await;
    f.plugins.cancel_review("another");
    f.plugins.cancel_review("r1");
    let ended = f.ended(&run).await;
    assert_eq!(
        (ended.state, ended.fault),
        (PluginRunState::Cancelled, None)
    );
}

#[tokio::test]
async fn open_url_opens_web_addresses_only() {
    let f = fixture();
    assert_eq!(f.run("demo.open").await.state, PluginRunState::Done);
    let refused = f.run("demo.open-file").await;
    assert_eq!(kind(&refused), Some(PluginFaultKind::Invalid));
    assert_eq!(
        refused.fault.unwrap().message,
        "ctx:open_url opens web addresses only, not \"file:///etc/passwd\""
    );
    assert_eq!(*f.opened.lock().unwrap(), ["https://example.com/a"]);
}

#[tokio::test]
async fn a_plugin_requires_only_its_own_files() {
    let f = fixture();
    let run = f.run("demo.escape").await;
    let message = run.fault.unwrap().message;
    assert!(
        message.contains("a plugin can only require its own files, like \"demo.api\""),
        "{message}"
    );
}

#[tokio::test]
async fn an_edited_plugin_is_read_and_loaded_again() {
    let f = fixture();
    assert_eq!(f.run("demo.ok").await.state, PluginRunState::Done);
    write(
        &f.root,
        "demo/plugin.lua",
        &DEMO.replace("title = \"Works\"", "title = \"Works now\""),
    );
    let run = f.run("demo.ok").await;
    assert_eq!(run.title, "Works now");
    assert_eq!(f.plugins.list()[0].commands[0].title, "Works now");
}

#[tokio::test]
async fn a_command_that_isnt_there_is_refused() {
    let f = fixture();
    let missing = f.plugins.run("demo.nope", "r1", None, f.publish()).err();
    assert_eq!(
        missing,
        Some(NoCommand("there's no plugin command \"demo.nope\"".into()))
    );
    assert!(f
        .plugins
        .run("ghost.open", "r1", None, f.publish())
        .is_err());
}

#[test]
fn bundled_core_scanners_read_with_their_metadata_in_order() {
    for plugin in crate::core::CORE {
        let source = plugin.file("plugin.lua").unwrap();
        let spec = crate::spec::read_named(plugin.name, source).unwrap();
        assert!(
            spec.problems.is_empty(),
            "{}: {:?}",
            plugin.name,
            spec.problems
        );
        assert_eq!(spec.name, plugin.name);
    }
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let scanners = plugins.core_scanners();
    assert_eq!(
        scanners
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str(), s.core))
            .collect::<Vec<_>>(),
        [
            ("trivy", "Trivy", true),
            ("semgrep", "Semgrep", true),
            ("osv-scanner", "OSV-Scanner", true),
            ("gitleaks", "Gitleaks", true),
            ("grype", "Grype", true),
            ("snyk", "Snyk", true),
        ]
    );
    assert_eq!(scanners[0].nothing_to_scan, Vec::<i32>::new());
    assert_eq!(scanners[1].command, ["semgrep"]);
    assert!(scanners[0].dynamic_args && scanners[1].dynamic_args);
    assert!(!scanners[2].dynamic_args);
    assert_eq!(scanners[2].nothing_to_scan, [128]);
    assert_eq!(
        scanners[3].command,
        [
            "gitleaks",
            "dir",
            "--report-format",
            "sarif",
            "--report-path",
            "-",
            "--exit-code",
            "0",
            "--no-banner",
            "--redact",
            "--log-level",
            "error",
            ".",
        ]
    );
    assert_eq!(scanners[5].install.as_deref(), Some("npm install -g snyk"));
}

#[tokio::test]
async fn core_scanner_args_resolve_from_options_and_the_checkout() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join(".semgrep.yml"), "rules: []\n").unwrap();
    let plugins = Plugins::new(
        std::path::PathBuf::from("."),
        Limits::default(),
        |_| {},
        |_| {},
    );
    plugins.follow_options(|name| {
        let mut map = serde_json::Map::new();
        if name == "trivy" {
            map.insert("severity".into(), serde_json::json!("high"));
            map.insert("scanners".into(), serde_json::json!(["secret"]));
        }
        map
    });
    let resolved = plugins
        .resolve_scanners(plugins.core_scanners(), repo.path().to_str().unwrap())
        .await;
    let trivy = resolved.iter().find(|s| s.id == "trivy").unwrap();
    assert_eq!(
        trivy.command,
        [
            "trivy",
            "fs",
            "--format",
            "sarif",
            "--quiet",
            "--scanners",
            "secret",
            "--severity",
            "CRITICAL,HIGH",
            ".",
        ]
    );
    let semgrep = resolved.iter().find(|s| s.id == "semgrep").unwrap();
    assert_eq!(
        semgrep.command,
        [
            "semgrep",
            "scan",
            "--sarif",
            "--quiet",
            "--metrics=off",
            "--config",
            ".semgrep.yml",
            ".",
        ]
    );
}

#[test]
fn bundled_plugins_are_listed_apart_named_by_what_they_add() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    assert_eq!(plugins.list(), []);
    let core = plugins.core_plugins();
    let named: Vec<(&str, &str)> = core
        .iter()
        .map(|p| (p.name.as_str(), p.label.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("trivy", "Trivy"),
            ("semgrep", "Semgrep"),
            ("osv-scanner", "OSV-Scanner"),
            ("gitleaks", "Gitleaks"),
            ("grype", "Grype"),
            ("snyk", "Snyk"),
            ("github", "GitHub"),
        ]
    );
    assert!(core.iter().all(|p| p.core && p.state == PluginState::On));
    assert_eq!(plugins.log_of("github"), Some(vec![]));
}

#[test]
fn bundled_github_forge_declares_its_contract() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let forges = plugins.forges();
    let github = forges.iter().find(|f| f.id == "github").unwrap();
    assert!(github.core);
    assert_eq!(github.title, "GitHub");
    assert_eq!(github.hosts, ["github.com"]);
    // What it has callbacks for: the rest are nit's own GitHub code.
    assert_eq!(
        github.methods,
        ["resolve_thread", "security_alerts", "viewed_marks"]
    );
    assert_eq!(github.events, ["comment", "approve", "request_changes"]);
    assert_eq!(github.viewed, "graphql");
}

#[allow(
    clippy::too_many_lines,
    reason = "one forge plugin's methods and errors"
)]
#[tokio::test]
async fn a_plugin_forge_answers_methods_for_its_hosts() {
    let f = fixture();
    for args in [
        vec!["init", "--quiet"],
        vec![
            "remote",
            "add",
            "origin",
            "https://codeberg.org/ada/app.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.root)
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    write(
        &f.root,
        "codeberg/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "codeberg" }
        nit.forge("codeberg", {
            title = "Codeberg",
            hosts = { "codeberg.org", "*.codeberg.org" },
            -- Declared, with no callback: left out, and said among its problems.
            methods = { "pull_request", "resolve_thread", "reply_thread", "viewed_marks" },
            events = { "comment" },
            viewed = "full",
        }, {
            pull_request = function(ctx, args)
                local remote = ctx:remote()
                return {
                    number = args.number,
                    title = args.title,
                    host = remote and remote.host or "none",
                    tags = { "a", "b" },
                    nested = { ok = true },
                    -- The one context: what a command gets, a forge method gets.
                    can = { exec = type(ctx.exec), http = type(ctx.http), log = type(ctx.log) },
                }
            end,
            resolve_thread = function(_, args)
                error("nope " .. tostring(args.id))
            end,
            reply_thread = function()
                error(nit.error("rate_limited", "slow down", { retry_after = 5 }))
            end,
        })
        "#,
    );
    let context = Arc::new(ReviewContext {
        repo: f.root.display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    assert_eq!(
        f.plugins.forge_for("codeberg.org").map(|f| f.title),
        Some("Codeberg".into())
    );
    assert_eq!(
        f.plugins.forge_for("git.codeberg.org").map(|f| f.title),
        Some("Codeberg".into())
    );
    assert_eq!(
        f.plugins.forge_for("github.com").map(|f| (f.id, f.core)),
        Some(("github".into(), true))
    );
    assert!(f.plugins.forge_for("example.com").is_none());

    let found = f
        .plugins
        .call_forge(
            "git.codeberg.org",
            "pull_request",
            serde_json::json!({ "number": 7, "title": "Hi" }),
            Arc::clone(&context),
        )
        .await
        .unwrap();
    assert_eq!(
        found,
        serde_json::json!({
            "number": 7,
            "title": "Hi",
            "host": "codeberg.org",
            "tags": ["a", "b"],
            "nested": { "ok": true },
            "can": { "exec": "function", "http": "function", "log": "function" },
        })
    );
    let codeberg = f.plugins.forge_for("codeberg.org").unwrap();
    assert_eq!(
        codeberg.methods,
        ["pull_request", "reply_thread", "resolve_thread"]
    );
    let problems = f
        .plugins
        .list()
        .into_iter()
        .find(|p| p.name == "codeberg")
        .unwrap()
        .problems;
    assert!(
        problems.iter().any(|p| p.contains("viewed_marks")),
        "{problems:?}"
    );
    let missing = f
        .plugins
        .call_forge(
            "codeberg.org",
            "post_review",
            serde_json::json!({}),
            Arc::clone(&context),
        )
        .await
        .unwrap_err();
    assert_eq!(
        missing,
        ForgeError::NotProvided("Codeberg doesn't provide post_review".into())
    );
    let failed = f
        .plugins
        .call_forge(
            "codeberg.org",
            "resolve_thread",
            serde_json::json!({ "id": 42 }),
            Arc::clone(&context),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&failed, ForgeError::Failed(why) if why.contains("nope 42")),
        "{failed:?}"
    );
    // A kind it raised keeps its kind, and never turns the plugin off, however often.
    for _ in 0..4 {
        let raised = f
            .plugins
            .call_forge(
                "codeberg.org",
                "reply_thread",
                serde_json::json!({}),
                Arc::clone(&context),
            )
            .await
            .unwrap_err();
        let ForgeError::Fault(fault) = raised else {
            panic!("{raised:?}")
        };
        assert_eq!(fault.kind, nit_app::types::PluginFaultKind::RateLimited);
        assert_eq!(fault.message, "slow down");
        assert!(fault.retry_at.is_some());
    }
    assert!(f.plugins.forge_for("codeberg.org").is_some(), "still on");
    let log: Vec<String> = f
        .plugins
        .log_of("codeberg")
        .unwrap()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        log.iter()
            .any(|l| l.starts_with("codeberg.resolve_thread: ") && l.contains("nope 42")),
        "{log:?}"
    );
    let none = f
        .plugins
        .call_forge(
            "example.com",
            "pull_request",
            serde_json::json!({}),
            context,
        )
        .await
        .unwrap_err();
    assert_eq!(
        none,
        ForgeError::NotProvided("no forge handles example.com".into())
    );
}

#[tokio::test]
async fn the_github_core_plugin_resolves_a_thread_through_its_forge() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&seen);
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + len {
                    break;
                }
            }
        }
        *captured.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let body = r#"{"data":{"resolveReviewThread":{"thread":{"id":"PRRT_1"}}}}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(reply.as_bytes());
    });
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/acme/shop.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let api = format!("http://127.0.0.1:{port}/graphql");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!("testtoken"));
            map.insert("api".into(), serde_json::json!(api));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: repo.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let input = forge::ResolveThreadInput {
        thread_id: "PRRT_1".into(),
        resolved: true,
    };
    let done = plugins
        .forge::<forge::ResolveThread>("github.com", &input, context)
        .await
        .unwrap();
    assert_eq!(done, forge::Done);
    let request = seen.lock().unwrap();
    assert!(request.contains("resolveReviewThread"), "{request}");
    assert!(request.contains("PRRT_1"), "{request}");
    assert!(request.contains("token testtoken"), "{request}");
}

#[tokio::test]
async fn the_github_core_plugin_sets_viewed_marks_through_its_forge() {
    let (port, seen) = one_json_answer(
        r#"{"data":{"m0":{"clientMutationId":null},"m1":{"clientMutationId":null}}}"#,
    );
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/acme/shop.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let api = format!("http://127.0.0.1:{port}/graphql");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!("testtoken"));
            map.insert("api".into(), serde_json::json!(api));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: repo.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let input = forge::SetViewedMarksInput {
        action: forge::Set,
        pr: "PR_1".into(),
        paths: vec!["a.ts".into(), "b.ts".into()],
        viewed: true,
    };
    plugins
        .forge::<forge::SetViewedMarks>("github.com", &input, context)
        .await
        .unwrap();
    let request = seen.lock().unwrap();
    assert!(request.contains("markFileAsViewed"), "{request}");
    assert!(
        request.contains("a.ts") && request.contains("b.ts"),
        "{request}"
    );
    assert!(request.contains("PR_1"), "{request}");
    assert!(request.contains("token testtoken"), "{request}");
}

#[tokio::test]
async fn the_github_core_plugin_reads_viewed_marks_through_its_forge() {
    let (port, seen) = one_json_answer(
        r#"{"data":{"repository":{"pullRequest":{"headRefOid":"abc","files":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{"path":"a.ts","viewerViewedState":"VIEWED"},{"path":"b.ts","viewerViewedState":"DISMISSED"}]}}}}}"#,
    );
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/acme/shop.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let api = format!("http://127.0.0.1:{port}/graphql");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!("testtoken"));
            map.insert("api".into(), serde_json::json!(api));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: repo.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let result = plugins
        .call_forge(
            "github.com",
            "viewed_marks",
            serde_json::json!({
                "action": "read",
                "owner": "acme",
                "name": "shop",
                "number": 7,
                "pr": "PR_1",
                "viewer": "ada",
            }),
            context,
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        serde_json::json!({
            "pr": "PR_1",
            "viewer": "ada",
            "head": "abc",
            "files": { "a.ts": "VIEWED", "b.ts": "DISMISSED" },
        })
    );
    let marks = forge::answer::<forge::ReadViewedMarks>(result).unwrap();
    assert_eq!(marks.head.as_deref(), Some("abc"));
    assert_eq!(marks.files["b.ts"], forge::ViewedState::Dismissed);
    let request = seen.lock().unwrap();
    assert!(request.contains("viewerViewedState"), "{request}");
    assert!(request.contains("\"number\":7"), "{request}");
    assert!(request.contains("token testtoken"), "{request}");
}

#[allow(
    clippy::too_many_lines,
    reason = "one core plugin method against local routes"
)]
#[tokio::test]
async fn the_github_core_plugin_reads_security_alerts_through_its_forge() {
    let (port, seen) = serve_json_by_path(&[
        (
            "dependabot/alerts",
            r#"[{"html_url":"https://example/1","dependency":{"manifest_path":"package-lock.json","package":{"name":"lodash"}},"security_advisory":{"cve_id":"CVE-1","summary":"Command Injection in lodash","severity":"high"}}]"#,
        ),
        (
            "code-scanning/alerts",
            r#"[{"html_url":"https://example/2","rule":{"id":"js/sql-injection","severity":"error","security_severity_level":"critical","description":"SQL injection"},"tool":{"name":"CodeQL"},"most_recent_instance":{"location":{"path":"src/db.ts","start_line":12,"end_line":14}}}]"#,
        ),
    ]);
    let repo = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec!["remote", "add", "origin", "https://github.com/o/r.git"],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let plugins = Plugins::new(dir.path().to_path_buf(), Limits::default(), |_| {}, |_| {});
    let rest = format!("http://127.0.0.1:{port}/api");
    plugins.follow_options(move |name| {
        let mut map = serde_json::Map::new();
        if name == "github" {
            map.insert("token".into(), serde_json::json!("testtoken"));
            map.insert("rest".into(), serde_json::json!(rest));
        }
        map
    });
    let context = Arc::new(ReviewContext {
        repo: repo.path().display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let result = plugins
        .call_forge(
            "github.com",
            "security_alerts",
            serde_json::json!({ "owner": "o", "name": "r", "number": 7 }),
            context,
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        serde_json::json!({
            "settings": "https://github.com/o/r/settings/security_analysis",
            "dependabot": {
                "state": "found",
                "alerts": [{
                    "scanner": "dependabot",
                    "path": "package-lock.json",
                    "line": 1,
                    "end": 1,
                    "severity": "high",
                    "rule": "CVE-1",
                    "title": "Command Injection in lodash",
                    "url": "https://example/1",
                }],
            },
            "code_scanning": {
                "state": "found",
                "alerts": [{
                    "scanner": "code-scanning",
                    "path": "src/db.ts",
                    "line": 12,
                    "end": 14,
                    "severity": "critical",
                    "rule": "js/sql-injection",
                    "title": "SQL injection (CodeQL)",
                    "url": "https://example/2",
                }],
            },
        })
    );
    let alerts = forge::answer::<forge::SecurityAlerts>(result).unwrap();
    assert!(matches!(alerts.code_scanning, forge::AlertRun::Found { alerts } if alerts.len() == 1));
    let requests = seen.lock().unwrap();
    assert!(
        requests.iter().any(|r| r.contains("ref=refs/pull/7/merge")),
        "{requests:?}"
    );
    assert!(requests.iter().all(|r| r.contains("token testtoken")));
}

#[tokio::test]
async fn a_plugin_reads_its_remote_and_makes_http_requests_with_permission() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0_u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong");
        }
    });
    let f = fixture();
    for args in [
        vec!["init", "--quiet"],
        vec![
            "remote",
            "add",
            "origin",
            "https://github.com/acme/shop.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.root)
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    write(
        &f.root,
        "net/plugin.lua",
        &format!(
            r#"
            local nit = require("nit")
            nit.plugin {{ name = "net", permissions = {{ "http" }} }}
            nit.command("probe", function(ctx)
                local remote = ctx:remote()
                ctx:log("info", remote.host .. " " .. remote.owner .. "/" .. remote.name)
                local r = ctx:http("http://127.0.0.1:{port}/x")
                ctx:log("info", tostring(r.ok) .. " " .. tostring(r.status) .. " " .. r.body)
            end)
            "#
        ),
    );
    write(
        &f.root,
        "nope/plugin.lua",
        &format!(
            r#"
            local nit = require("nit")
            nit.plugin {{ name = "nope" }}
            nit.command("probe", function(ctx)
                ctx:http("http://127.0.0.1:{port}/x")
            end)
            "#
        ),
    );
    let context = Arc::new(ReviewContext {
        repo: f.root.display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec![],
    });
    let run = f
        .plugins
        .run_with_review(
            "net.probe",
            "r1",
            None,
            f.publish(),
            Some(Arc::clone(&context)),
        )
        .unwrap();
    let ended = f.ended(&run).await;
    assert_eq!((ended.state, ended.fault), (PluginRunState::Done, None));
    let log: Vec<String> = f
        .plugins
        .log_of("net")
        .unwrap()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(log.iter().any(|l| l == "github.com acme/shop"), "{log:?}");
    assert!(log.iter().any(|l| l == "true 200 pong"), "{log:?}");

    let refused = f
        .plugins
        .run_with_review("nope.probe", "r1", None, f.publish(), Some(context))
        .unwrap();
    let refused = f.ended(&refused).await;
    assert_eq!(refused.state, PluginRunState::Failed);
    let message = refused.fault.map_or_else(String::new, |f| f.message);
    assert!(
        message.contains("ctx:http needs the \"http\" permission"),
        "{message}"
    );
}

#[tokio::test]
async fn a_plugin_adds_scanners_with_their_commands_and_a_wrong_one_is_left_out_saying_why() {
    let f = fixture();
    write(
        &f.root,
        "acme/plugin.lua",
        r#"return nit.plugin({
	name = "acme",
	scanners = {
		{ id = "acme.rules", name = "Acme rules", command = { "acme-scan", "--sarif", "." } },
		{ id = "other.rules", name = "Theirs", command = { "x" } },
		{ id = "acme.empty", name = "Empty" },
		{ id = "acme.rules", name = "Again", command = { "y" } },
	},
})"#,
    );
    assert_eq!(
        f.plugins.scanners(),
        [Scanner {
            id: "acme.rules".into(),
            name: "Acme rules".into(),
            command: vec!["acme-scan".into(), "--sarif".into(), ".".into()],
            about: String::new(),
            install: None,
            link: None,
            nothing_to_scan: vec![],
            core: false,
            dynamic_args: false,
        }]
    );
    let acme = f
        .plugins
        .list()
        .into_iter()
        .find(|p| p.name == "acme")
        .unwrap();
    assert_eq!(
        acme.problems,
        [
            "scanners[2] is left out: its id \"other.rules\" must start with \"acme.\"",
            "scanners[3] is left out: it has no command: a list of words, like { \"my-scanner\", \"--sarif\" }",
            "acme.rules is declared twice: the second is left out",
        ]
    );
}

#[tokio::test]
async fn a_plugin_your_config_turns_off_is_listed_but_its_commands_dont_run() {
    let f = fixture();
    write(
        &f.root,
        "broken/plugin.lua",
        "return nit.plugin({ name = 'broken',, })",
    );
    f.plugins.follow(|name| name != "demo" && name != "broken");
    let list = f.plugins.list();
    assert_eq!(
        list.iter()
            .map(|p| (p.name.as_str(), p.state, p.error.is_some()))
            .collect::<Vec<_>>(),
        [
            ("broken", PluginState::Disabled, true),
            ("demo", PluginState::Disabled, false)
        ]
    );
    assert!(
        !list[1].commands.is_empty(),
        "its commands are still listed"
    );
    let refused = f
        .plugins
        .run("demo.ok", "r1", None, f.publish())
        .unwrap_err();
    assert_eq!(refused.0, "Demo is turned off in your settings");
}

#[tokio::test]
async fn a_registered_plugin_runs_the_command_it_is_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    write(
        &root,
        "demo/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin {
            name = "demo",
            version = "1.0.0",
            description = "A registered plugin",
        }
        local options = nit.options { team = "CAR", count = 2 }
        nit.command("ok", {
            title = "Works",
            keys = "g d",
            when = "review",
        }, function(ctx)
            ctx:log("info", "team " .. options.team .. " " .. options.count .. " " .. ctx.options.team)
        end)
        nit.command("broken", { title = "Broken" }, function(ctx)
            error("broken hook")
        end)
        nit.command("where", function(ctx)
            local r = ctx.review
            ctx:log("info", r.branch .. " " .. r.base .. " " .. r.merge_base .. " " .. #r.files .. " " .. r.files[2])
        end)
        "#,
    );
    let opened = Arc::new(Mutex::new(vec![]));
    let printed = Arc::new(Mutex::new(vec![]));
    let (o, p) = (opened.clone(), printed.clone());
    let plugins = Plugins::new(
        root.clone(),
        Limits {
            command: Duration::from_millis(300),
            ..Limits::default()
        },
        move |url| o.lock().unwrap().push(url),
        move |line| p.lock().unwrap().push(line.to_string()),
    );
    let f = Fixture {
        _dir: dir,
        root,
        plugins,
        seen: Arc::default(),
        opened,
        printed,
    };
    let list = f.plugins.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].version, "1.0.0");
    assert_eq!(list[0].commands.len(), 3);
    assert_eq!(
        f.plugins.source_of("demo"),
        Some((f.root.join("demo/plugin.lua"), 1))
    );
    f.plugins.follow_options(|name| {
        let mut map = serde_json::Map::new();
        if name == "demo" {
            map.insert("team".into(), serde_json::json!("ENG"));
        }
        map
    });

    let ended = f.run("demo.ok").await;
    assert_eq!((ended.state, ended.fault), (PluginRunState::Done, None));
    assert!(
        f.log().iter().any(|l| l.contains("team ENG 2 ENG")),
        "{:?}",
        f.log()
    );

    let broken = f.run("demo.broken").await;
    assert_eq!(broken.state, PluginRunState::Failed);
    let message = broken.fault.map_or_else(String::new, |f| f.message);
    assert!(message.contains("broken hook"), "{message}");

    let context = Arc::new(ReviewContext {
        repo: "/repo".into(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec!["a.ts".into(), "b.rs".into()],
    });
    let started = f
        .plugins
        .run_with_review("demo.where", "r1", None, f.publish(), Some(context))
        .unwrap();
    let where_run = f.ended(&started).await;
    assert_eq!(
        (where_run.state, where_run.fault),
        (PluginRunState::Done, None)
    );
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("feature main abc 2 b.rs")),
        "{:?}",
        f.log()
    );
}

#[test]
fn a_plugin_lists_its_options_defaults_for_settings() {
    let f = fixture();
    write(
        &f.root,
        "opts/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "opts" }
        nit.options { token = "", n = 7, on = true }
        nit.command("run", function() end)
        "#,
    );
    let opts = f
        .plugins
        .list()
        .into_iter()
        .find(|p| p.name == "opts")
        .unwrap();
    assert_eq!(
        opts.options,
        std::collections::BTreeMap::from([
            ("n".into(), serde_json::json!(7)),
            ("on".into(), serde_json::json!(true)),
            ("token".into(), serde_json::json!("")),
        ])
    );
    let demo = f
        .plugins
        .list()
        .into_iter()
        .find(|p| p.name == "demo")
        .unwrap();
    assert_eq!(demo.options, std::collections::BTreeMap::new());
}

#[tokio::test]
async fn a_plugin_checks_changed_files_with_host_search_and_reports_findings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    write(
        &root,
        "todos/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin {
            name = "todos",
            version = "1.0.0",
            description = "Check TODOs.",
        }
        local options = nit.options { marker = "TODO" }
        nit.check("todo", {
            title = "No TODOs",
            paths = { "src/**" },
            languages = { "rust" },
        }, function(ctx)
            ctx:log("info", ctx.file.path .. " " .. ctx.review.branch)
            local hits = ctx:find(options.marker)
            if hits[1] then
                ctx:report(hits[1].line, hits[1].text .. " #" .. tostring(ctx:line(hits[1].line)))
            end
            local all = ctx:find("note", { all = true })
            if all[1] then
                ctx:report(all[1].line, "all " .. #all .. " " .. ctx.file.lines[1] .. " " .. tostring(ctx:text():find("note", 1, true)))
            end
            local limited = ctx:find("TODO", { all = true, limit = 1 })
            ctx:log("info", "limited " .. #limited)
        end)
        nit.check("broken", function()
            error("check broke")
        end)
        "#,
    );
    let opened = Arc::new(Mutex::new(vec![]));
    let printed = Arc::new(Mutex::new(vec![]));
    let (o, p) = (opened.clone(), printed.clone());
    let plugins = Plugins::new(
        root.clone(),
        Limits {
            command: Duration::from_millis(400),
            ..Limits::default()
        },
        move |url| o.lock().unwrap().push(url),
        move |line| p.lock().unwrap().push(line.to_string()),
    );
    let f = Fixture {
        _dir: dir,
        root,
        plugins,
        seen: Arc::default(),
        opened,
        printed,
    };
    let context = Arc::new(ReviewContext {
        repo: "/repo".into(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec!["src/a.rs".into(), "src/b.md".into(), "src/c.rs".into()],
    });
    let input = |path: &str, text: &str, lines: Vec<u32>| CheckInput {
        path: path.into(),
        text: text.into(),
        lines,
    };
    let findings = f
        .plugins
        .run_checks(
            "r1",
            context,
            vec![
                input(
                    "src/a.rs",
                    "// note\nfn main() {\n    // TODO fix\n}\n",
                    vec![3],
                ),
                input("src/b.md", "TODO in markdown\n", vec![1]),
                input("src/c.rs", "fn other() {}\n", vec![1]),
                input("other.rs", "// TODO elsewhere\n", vec![1]),
            ],
        )
        .await;
    assert_eq!(
        findings
            .iter()
            .map(|f| (
                f.check.as_str(),
                f.path.as_str(),
                f.line,
                f.message.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("todos.todo", "src/a.rs", 1, "all 1 3 4"),
            (
                "todos.todo",
                "src/a.rs",
                3,
                "    // TODO fix #    // TODO fix"
            ),
        ]
    );
    let log: Vec<String> = f
        .plugins
        .log_of("todos")
        .unwrap()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        log.iter().any(|l| l.contains("src/a.rs feature")),
        "{log:?}"
    );
    assert!(
        log.iter().any(|l| l.contains("src/c.rs feature")),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("src/b.md")), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("other.rs")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("check broke")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("limited 1")), "{log:?}");
    assert_eq!(
        f.plugins
            .list()
            .into_iter()
            .find(|p| p.name == "todos")
            .map(|p| p.state),
        Some(PluginState::On),
        "one broken check doesn't turn the plugin off"
    );
}

#[tokio::test]
async fn a_plugin_reads_lists_and_searches_the_review_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/a.rs"), "fn a() {}\n// TODO one\n").unwrap();
    std::fs::write(repo.join("b.md"), "TODO note\n").unwrap();
    for args in [vec!["init", "--quiet"], vec!["add", "src/a.rs", "b.md"]] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(&args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let plugins_dir = dir.path().join("plugins");
    write(
        &plugins_dir,
        "reader/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "reader" }
        nit.command("probe", function(ctx)
            local text, err = ctx:read("src/a.rs")
            local shown = text and (text:gsub("\n", "|"))
            ctx:log("info", "read " .. tostring(shown) .. " " .. tostring(err))
            local missing, why = ctx:read("../secret")
            ctx:log("info", "escape " .. tostring(missing) .. " " .. tostring(why))
            local files = ctx:files("src/")
            ctx:log("info", "files " .. #files .. " " .. files[1])
            local hits = ctx:search("TODO", { languages = { "rust" } })
            ctx:log("info", "search " .. #hits .. " " .. hits[1].path .. ":" .. hits[1].line .. " " .. hits[1].text)
        end)
        "#,
    );
    let opened = Arc::new(Mutex::new(vec![]));
    let printed = Arc::new(Mutex::new(vec![]));
    let (o, p) = (opened.clone(), printed.clone());
    let plugins = Plugins::new(
        plugins_dir,
        Limits {
            command: Duration::from_millis(500),
            ..Limits::default()
        },
        move |url| o.lock().unwrap().push(url),
        move |line| p.lock().unwrap().push(line.to_string()),
    );
    let f = Fixture {
        _dir: dir,
        root: repo.clone(),
        plugins,
        seen: Arc::default(),
        opened,
        printed,
    };
    let context = Arc::new(ReviewContext {
        repo: repo.display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec!["src/a.rs".into()],
    });
    let run = f
        .plugins
        .run_with_review("reader.probe", "r1", None, f.publish(), Some(context))
        .unwrap();
    let ended = f.ended(&run).await;
    assert_eq!((ended.state, ended.fault), (PluginRunState::Done, None));
    let log: Vec<String> = f
        .plugins
        .log_of("reader")
        .unwrap()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        log.iter().any(|l| l == "read fn a() {}|// TODO one| nil"),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l == "escape nil ../secret isn't a path inside the repository"),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l == "files 1 src/a.rs"), "{log:?}");
    assert!(
        log.iter().any(|l| l == "search 1 src/a.rs:2 // TODO one"),
        "{log:?}"
    );
}

#[tokio::test]
async fn a_plugin_command_runs_a_program_only_with_the_process_permission() {
    let f = fixture();
    write(&f.root, "note.txt", "hello from the repo\n");
    write(
        &f.root,
        "runner/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "runner", permissions = { "process" } }
        nit.command("run", function(ctx)
            local r = ctx:exec("cat", { "note.txt" })
            local shown = (r.stdout:gsub("\n", "|"))
            ctx:log("info", tostring(r.ok) .. " " .. tostring(r.code) .. " " .. shown)
            local slow = ctx:exec("sh", { "-c", "sleep 2" }, { timeout = 0.1 })
            ctx:log("info", tostring(slow.ok) .. " " .. tostring(slow.error))
        end)
        "#,
    );
    write(
        &f.root,
        "nope/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "nope" }
        nit.command("run", function(ctx)
            ctx:exec("echo", { "hi" })
        end)
        "#,
    );
    let context = Arc::new(ReviewContext {
        repo: f.root.display().to_string(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec!["note.txt".into()],
    });
    let run = f
        .plugins
        .run_with_review(
            "runner.run",
            "r1",
            None,
            f.publish(),
            Some(Arc::clone(&context)),
        )
        .unwrap();
    let ended = f.ended(&run).await;
    assert_eq!((ended.state, ended.fault), (PluginRunState::Done, None));
    let log: Vec<String> = f
        .plugins
        .log_of("runner")
        .unwrap()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        log.iter().any(|l| l == "true 0 hello from the repo|"),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|l| l.starts_with("false ") && l.contains("took longer")),
        "{log:?}"
    );

    let refused = f
        .plugins
        .run_with_review("nope.run", "r1", None, f.publish(), Some(context))
        .unwrap();
    let refused = f.ended(&refused).await;
    assert_eq!(refused.state, PluginRunState::Failed);
    let message = refused.fault.map_or_else(String::new, |f| f.message);
    assert!(
        message.contains("ctx:exec needs the \"process\" permission"),
        "{message}"
    );
}

#[tokio::test]
async fn a_plugins_checks_dont_run_when_its_config_turns_it_off() {
    let f = fixture();
    write(
        &f.root,
        "todos/plugin.lua",
        r#"
        local nit = require("nit")
        nit.plugin { name = "todos" }
        nit.check("todo", function(ctx)
            ctx:report(1, "found")
        end)
        "#,
    );
    f.plugins.follow(|name| name != "todos");
    let context = Arc::new(ReviewContext {
        repo: "/repo".into(),
        branch: "feature".into(),
        base: "main".into(),
        merge_base: "abc".into(),
        files: vec!["a.rs".into()],
    });
    let findings = f
        .plugins
        .run_checks(
            "r1",
            context,
            vec![CheckInput {
                path: "a.rs".into(),
                text: "x\n".into(),
                lines: vec![1],
            }],
        )
        .await;
    assert_eq!(findings.len(), 0);
    assert_eq!(
        f.plugins
            .list()
            .into_iter()
            .find(|p| p.name == "todos")
            .map(|p| p.state),
        Some(PluginState::Disabled)
    );
}

#[tokio::test]
async fn a_plugins_folder_and_source_are_found_by_its_name_only() {
    let f = fixture();
    write(
        &f.root,
        "broken/plugin.lua",
        "return nit.plugin({\n\tname = 'broken',,\n})",
    );
    assert_eq!(f.plugins.folder_of("demo"), Some(f.root.join("demo")));
    for outside in ["", ".", "..", "../demo", "demo/..", ".hidden", "missing"] {
        assert_eq!(f.plugins.folder_of(outside), None, "{outside:?}");
    }
    assert_eq!(
        f.plugins.source_of("demo"),
        Some((f.root.join("demo/plugin.lua"), 1))
    );
    assert_eq!(
        f.plugins.source_of("broken"),
        Some((f.root.join("broken/plugin.lua"), 2)),
        "at its error's line"
    );
}
