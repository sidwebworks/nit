#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    reason = "tests fail by panicking"
)]
//! nit's tools as an agent meets them: `nit mcp` on stdio, the daemon it starts behind it on
//! HTTP, and a real repository with a real change. Every answer is checked for what it says,
//! at the protocol revision of 2025 (`initialize`) and of 2026-07-28 (`server/discover`, a
//! `_meta` on every request).
//!
//! The daemon is this build's, kept apart from yours: its own port, data, config and keychain
//! folders, no GitHub account, and no language server started for the agent.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

const NIT: &str = env!("CARGO_BIN_EXE_nit");

/// A repository whose branch changes what a function throws: a 429's body becomes JSON. Its
/// main is `origin/main`, as a clone's is.
fn fixture(root: &Path) {
    let write = |path: &str, text: &str| {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    };
    let auth = |body: &str| {
        format!("export function requirePermissions(user) {{\n  if (!user.ok) {{\n    throw new Response({body}, {{\n      status: 429,\n    }});\n  }}\n  return user;\n}}\n")
    };
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=nit", "-c", "user.email=nit@localhost"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    // A commit before the base, so origin/develop has a different merge base than origin/main.
    write("src/auth.ts", &auth("\"Old limit exceeded\""));
    git(&["add", "."]);
    git(&["commit", "-qm", "root"]);
    write("src/auth.ts", &auth("\"Rate limit exceeded\""));
    write(
        "src/routes/orders.ts",
        "import { requirePermissions } from \"../auth\";\nexport const orders = (u) => requirePermissions(u);\n",
    );
    write(
        "src/spec.ts",
        "export const responses = {\n  \"429\": {\n    description: \"Rate limited\",\n    content: text\n  },\n};\n",
    );
    write(
        "package.json",
        "{\"name\": \"app\", \"dependencies\": {\"leftpad\": \"1.2.3\"}}\n",
    );
    write(".gitignore", "node_modules/\n");
    write(
        "node_modules/leftpad/package.json",
        "{\"name\": \"leftpad\", \"version\": \"1.2.3\", \"main\": \"index.js\"}\n",
    );
    write(
        "node_modules/leftpad/index.js",
        "module.exports = function leftpad(text, width) {\n  if (width < 0) throw new RangeError(\"width\");\n  return String(text).padStart(width);\n};\n",
    );
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/develop", "HEAD~1"]);
    git(&["checkout", "-qb", "json-body"]);
    write(
        "src/auth.ts",
        &auth("JSON.stringify({ error: \"Rate limit exceeded\" })"),
    );
    git(&["commit", "-qam", "Send the 429's body as JSON"]);
}

/// The folders and port of a daemon of its own.
struct Daemon {
    _dir: tempfile::TempDir,
    env: Vec<(&'static str, PathBuf)>,
    port: String,
}

impl Daemon {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(config.join("nit")).unwrap();
        // The agent's questions are answered by nit's own reading: no server starts mid-test,
        // and no dependency is fetched.
        std::fs::write(
            config.join("nit/config.toml"),
            "[ai]\nstart-language-servers = false\nfetch-sources = false\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("gh")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
            .to_string();
        let env = vec![
            ("NIT_DATA_DIR", dir.path().join("data")),
            ("XDG_CONFIG_HOME", config),
            ("NIT_KEYCHAIN_DIR", dir.path().join("keychain")),
            ("GH_CONFIG_DIR", dir.path().join("gh")),
        ];
        Self {
            _dir: dir,
            env,
            port,
        }
    }

    fn data(&self) -> &Path {
        &self.env[0].1
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(NIT);
        command
            .args(args)
            .env("NIT_PORT", &self.port)
            .env("NIT_NO_OPEN", "1")
            .env_remove("NIT_PR");
        for (k, v) in &self.env {
            command.env(k, v);
        }
        command
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.command(&["stop"]).output();
    }
}

/// `nit mcp` for `repo`, spoken to one line at a time.
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
    /// What a 2026-07-28 client puts in every request.
    meta: Option<Value>,
}

impl Mcp {
    fn start(daemon: &Daemon, repo: &Path) -> Self {
        let mut child = daemon
            .command(&["mcp", "--repo", repo.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 0,
            meta: None,
        }
    }

    /// The answer to `method`, notifications before it passed over.
    fn ask(&mut self, method: &str, mut params: Value) -> Value {
        self.next += 1;
        if let (Some(meta), Some(p)) = (&self.meta, params.as_object_mut()) {
            p.insert("_meta".into(), meta.clone());
        }
        let id = self.next;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut text = String::new();
            assert!(
                self.stdout.read_line(&mut text).unwrap() > 0,
                "nit mcp closed"
            );
            let answer: Value = serde_json::from_str(&text).unwrap();
            if answer["id"] == id {
                return answer;
            }
        }
    }

    /// The text a tool answered, and whether it said it failed.
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let answer = self.ask("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &answer["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool}: {answer}"))
            .to_owned();
        (text, result["isError"] == true)
    }

    fn notify(&mut self, method: &str) {
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "method": method})
        )
        .unwrap();
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const TOOLS: [&str; 12] = [
    "review", "impact", "diff", "read", "symbol", "search", "checks", "source", "execute",
    "comment", "comments", "reply",
];

fn names(listed: &Value) -> Vec<String> {
    listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{listed}"))
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A tool's answer asked again is kept and given byte for byte, and a program over the tools
/// (`execute`) gets their data and returns only what it says, but can't call one that writes.
fn kept_and_run_as_a_program(mcp: &mut Mcp, diff: String) {
    // diff again: kept, and given byte for byte.
    assert_eq!(
        mcp.call("diff", json!({"at": "src/auth.ts"})),
        (diff, false)
    );

    // execute: a program over the tools, which gets their data and returns only what it says.
    let program = "const [found, diff] = await Promise.all([\n  tools.search({ find: ['status: 429'] }),\n  tools.diff({}),\n]);\nreturn { hits: found.hits.length, files: diff.files.map((f) => f.path) };";
    let (ran, failed) = mcp.call("execute", json!({"program": program}));
    assert!(!failed, "{ran}");
    assert_eq!(
        serde_json::from_str::<Value>(&ran).unwrap(),
        json!({"hits": 1, "files": ["src/auth.ts"]}),
        "{ran}"
    );
    let (refused, failed) = mcp.call(
        "execute",
        json!({"program": "return await tools.comment({});"}),
    );
    assert!(failed, "{refused}");
}

#[test]
fn the_tools_answer_a_real_change_at_both_protocol_revisions() {
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path());
    let daemon = Daemon::new();

    // 2025: initialize, then the tools.
    let mut old = Mcp::start(&daemon, repo.path());
    let hello = old.ask(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18", "{hello}");
    assert_eq!(hello["result"]["serverInfo"]["name"], "nit");
    old.notify("notifications/initialized");
    let listed = old.ask("tools/list", json!({}));
    assert_eq!(names(&listed), TOOLS);

    // review: the change, then what it can break and its CI, in one answer.
    let (first, failed) = old.call("review", json!({"target": "here"}));
    assert!(!failed, "{first}");
    for want in [
        "json-body into main",
        "src/auth.ts  +1 -1",
        "No pull request, so no description or CI.",
        "== Check and report these",
        "Contract: src/spec.ts:2 declares",
        "== What it can break (impact)",
        "requirePermissions,src/auth.ts:1,",
        "throws",
        "== The change",
        "Next: diff {}",
    ] {
        assert!(first.contains(want), "review: {want} not in {first}");
    }
    assert!(!first.contains("== CI"), "no pull request, no CI: {first}");

    // impact: what reads the thrown value, the spec's status key first; not the caller.
    let (impact, _) = old.call("impact", json!({}));
    let status = impact
        .split_once("status 429 (")
        .unwrap_or_else(|| panic!("{impact}"))
        .1;
    assert!(
        status
            .lines()
            .nth(1)
            .is_some_and(|l| l.starts_with("src/spec.ts:2  \"429\": {")),
        "{impact}"
    );
    assert!(!impact.contains("src/routes/orders.ts:2"), "{impact}");

    // diff: the changed tokens marked, the file named.
    let (diff, _) = old.call("diff", json!({"at": "src/auth.ts"}));
    assert!(diff.contains("src/auth.ts"), "{diff}");
    assert!(diff.contains("JSON.stringify"), "{diff}");

    // symbol: the declaration through the import, and the call among the uses.
    let (symbol, _) = old.call(
        "symbol",
        json!({"name": "requirePermissions", "at": "src/routes/orders.ts:2", "show": ["definition", "uses"]}),
    );
    assert!(symbol.contains("src/auth.ts:1"), "{symbol}");
    assert!(
        symbol.contains(
            "src/routes/orders.ts:2  export const orders = (u) => requirePermissions(u);"
        ),
        "{symbol}"
    );

    kept_and_run_as_a_program(&mut old, diff);

    // checks: no pull request on GitHub, said so.
    let (checks, _) = old.call("checks", json!({}));
    assert!(checks.starts_with("No pull request"), "{checks}");

    // source: the installed copy at its version, the line that throws.
    let (source, failed) = old.call(
        "source",
        json!({"package": "leftpad", "find": "RangeError"}),
    );
    assert!(!failed, "{source}");
    assert!(source.contains("1.2.3"), "{source}");
    assert!(source.contains("throw new RangeError"), "{source}");

    // search and read, and an input the tool can't take.
    let (found, _) = old.call("search", json!({"find": ["status: 429", "nowhere at all"]}));
    assert!(
        found.starts_with("\"status: 429\": 1 line in 1 file; \"nowhere at all\": none"),
        "{found}"
    );
    // search by shape: the throw over three lines is one place, and a broken pattern says what
    // a pattern is.
    let (shaped, failed) = old.call("search", json!({"pattern": "throw new Response($$$)"}));
    assert!(
        !failed
            && shaped.starts_with("1 place with the shape throw new Response($$$)")
            && shaped.contains("src/auth.ts:3"),
        "{shaped}"
    );
    let (none, _) = old.call(
        "search",
        json!({"pattern": "throw new Response($$$)", "scope": "src/routes/"}),
    );
    assert!(none.starts_with("Nothing has the shape"), "{none}");
    let (broken, failed) = old.call("search", json!({"pattern": "throw new Response("}));
    assert!(failed && broken.contains("$$$ for any number"), "{broken}");
    let (lines, _) = old.call("read", json!({"at": "src/auth.ts:3-4"}));
    assert!(lines.contains("3  "), "{lines}");
    let (wrong, failed) = old.call("read", json!({"path": "src/auth.ts"}));
    assert!(failed && wrong.contains("missing field `at`"), "{wrong}");

    comments_wait_in_nit(&mut old);

    at_2026_07_28(&daemon, repo.path());
    outside_a_repository();
}

/// The review tool can compare a folder with another base, check its branch without switching,
/// keep the comparison across a reconnect, and clear it on a later call.
#[test]
fn a_folder_review_keeps_its_base_and_branch() {
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path());
    let daemon = Daemon::new();
    let mut agent = Mcp::start(&daemon, repo.path());
    agent.ask(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    let path = repo.path().to_str().unwrap();
    let head = || {
        let out = Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };

    // A folder path with a base compares the checked-out branch against that base.
    let (first, failed) = agent.call(
        "review",
        json!({"target": path, "base": "origin/develop", "branch": "json-body"}),
    );
    assert!(!failed, "{first}");
    assert!(first.contains("json-body into origin/develop"), "{first}");
    assert!(first.contains("package.json"), "{first}");

    // A different branch is refused without switching, and leaves the comparison where it was.
    let (wrong, failed) = agent.call(
        "review",
        json!({"target": path, "base": "origin/develop", "branch": "main"}),
    );
    assert!(failed, "{wrong}");
    assert!(
        wrong.contains("This folder is on another branch")
            && wrong.contains("json-body")
            && wrong.contains("main"),
        "{wrong}"
    );
    assert_eq!(head(), "json-body");
    let (still, failed) = agent.call("diff", json!({}));
    assert!(!failed && still.contains("package.json"), "{still}");

    // base with a branch target is refused, and leaves the comparison where it was.
    let (refused, failed) = agent.call(
        "review",
        json!({"target": "main", "base": "origin/develop"}),
    );
    assert!(failed, "{refused}");
    assert!(
        refused.contains("base applies to a folder target, not a branch or pull request"),
        "{refused}"
    );
    let (still, failed) = agent.call("diff", json!({}));
    assert!(!failed && still.contains("package.json"), "{still}");

    // After a reconnect, the same folder, base and branch come back.
    daemon.command(&["stop"]).output().unwrap();
    let (again, failed) = agent.call("diff", json!({}));
    assert!(
        !failed && again.contains("JSON.stringify") && again.contains("package.json"),
        "{again}"
    );

    // Omitting base and branch on a later call clears them: the folder's own comparison.
    let (cleared, failed) = agent.call("review", json!({"target": path}));
    assert!(
        !failed && cleared.contains("json-body into main"),
        "{cleared}"
    );
    assert!(!cleared.contains("package.json"), "{cleared}");

    // branch alone checks the folder's branch and uses the default base.
    let (branch_only, failed) =
        agent.call("review", json!({"target": path, "branch": "json-body"}));
    assert!(
        !failed && branch_only.contains("json-body into main"),
        "{branch_only}"
    );
    let (wrong, failed) = agent.call("review", json!({"target": path, "branch": "main"}));
    assert!(
        failed && wrong.contains("This folder is on another branch"),
        "{wrong}"
    );
    assert_eq!(head(), "json-body");
}

/// Started outside a repository, with nothing open: nit mcp answers these itself.
fn outside_a_repository() {
    let nowhere = tempfile::tempdir().unwrap();
    let alone = Daemon::new();
    let mut new = Mcp::start(&alone, nowhere.path());
    new.meta = Some(meta_2026_07_28());
    says_how_long_to_keep(&mut new);
    let (why, failed) = new.call("impact", json!({}));
    assert!(
        failed && why.starts_with("No review is chosen yet"),
        "{why}"
    );
}

/// comment: an agent's comments are drafts of the review, and are told apart by what became of them.
fn comments_wait_in_nit(agent: &mut Mcp) {
    let asked = json!({"comments": [
        {"at": "src/auth.ts:1", "body": "question: who reads the status?"},
        {"at": "src/auth.ts:900", "body": "not in the diff"},
    ]});
    let (said, failed) = agent.call("comment", asked.clone());
    assert!(!failed, "{said}");
    assert!(said.starts_with("1 comment added"), "{said}");
    assert!(
        said.contains("src/auth.ts:900  not added: not lines of one hunk"),
        "{said}"
    );
    let (again, _) = agent.call("comment", asked);
    assert!(again.contains("src/auth.ts:1  already there"), "{again}");
    let (wrong, failed) = agent.call("comment", json!({"comments": "x"}));
    assert!(failed && wrong.contains("The form:"), "{wrong}");

    // The agent's own comments are proposals for the reviewer, never comments for it to work
    // through.
    let (open, failed) = agent.call("comments", json!({"wait": false}));
    assert!(!failed && open.starts_with("No comments open."), "{open}");
    let (unknown, failed) = agent.call("reply", json!({"id": "c_nope", "body": "Done."}));
    assert!(
        failed && unknown.contains("comments lists the open ones"),
        "{unknown}"
    );
}

/// What a 2026-07-28 client says in every request.
fn meta_2026_07_28() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "0"},
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

/// What a 2026-07-28 client may cache says so, or a strict one refuses nit's tools.
fn says_how_long_to_keep(new: &mut Mcp) {
    for method in ["server/discover", "tools/list", "prompts/list"] {
        let answer = new.ask(method, json!({}));
        let result = &answer["result"];
        assert_eq!(result["resultType"], "complete", "{method}: {answer}");
        assert_eq!(result["ttlMs"], 0, "{method}: {answer}");
        assert_eq!(result["cacheScope"], "private", "{method}: {answer}");
    }
}

/// Protocol 2026-07-28: server/discover, and every request says its revision in _meta.
fn at_2026_07_28(daemon: &Daemon, repo: &Path) {
    let mut new = Mcp::start(daemon, repo);
    new.meta = Some(meta_2026_07_28());
    let found = new.ask("server/discover", json!({}));
    let versions = &found["result"]["supportedVersions"];
    assert!(
        versions
            .as_array()
            .is_some_and(|v| v.contains(&json!("2026-07-28")) && v.contains(&json!("2025-06-18"))),
        "{found}"
    );
    assert!(
        found["result"]["capabilities"]["tools"].is_object(),
        "{found}"
    );
    let stream = new.ask("subscriptions/listen", json!({}));
    assert_eq!(stream["error"]["code"], -32601, "{stream}");
    assert_eq!(names(&new.ask("tools/list", json!({}))), TOOLS);
    says_how_long_to_keep(&mut new);
    let (first, failed) = new.call("review", json!({"target": "here"}));
    assert!(
        !failed && first.contains("== What it can break (impact)") && first.contains("status 429"),
        "{first}"
    );
    let reviewed = new.ask(
        "tools/call",
        json!({"name": "search", "arguments": {"find": ["leftpad"]}}),
    );
    assert_eq!(reviewed["result"]["resultType"], "complete", "{reviewed}");
    let prompt = new.ask("prompts/get", json!({"name": "nit-what-breaks"}));
    assert!(
        prompt["result"]["messages"][0]["content"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("`impact`")),
        "{prompt}"
    );
}

/// A daemon told to stop leaves: a connection that never finishes its request doesn't hold it.
#[test]
fn a_stuck_connection_does_not_keep_a_stopped_nit_alive() {
    use std::time::{Duration, Instant};

    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path());
    let daemon = Daemon::new();
    let mut agent = Mcp::start(&daemon, repo.path());
    agent.ask(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    let hello = std::fs::read_to_string(daemon.data().join("daemon.lock")).unwrap();
    let hello: Value = serde_json::from_str(&hello).unwrap();
    let pid = hello["pid"].as_u64().unwrap().to_string();
    let alive = || {
        Command::new("kill")
            .args(["-0", &pid])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(alive());
    let port = hello["port"].as_u64().unwrap();
    let mut stuck = std::net::TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    stuck.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    // Its parent, which would leave it a zombie.
    drop(agent);
    daemon.command(&["stop"]).output().unwrap();
    let began = Instant::now();
    while alive() && began.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(), "nit is still there {:?} later", began.elapsed());
    drop(stuck);
}
