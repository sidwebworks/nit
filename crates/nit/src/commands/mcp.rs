//! `nit mcp`: nit's code tools for any agent, as an MCP server on stdin and stdout, passed on to
//! the tools of a review the daemon has open.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::link::{
    answered, connect_or_start, Described, How, Request, ReviewSummary, Reviews, Tools, Worktree,
};
use nit_ai::tools::first_turn::FIRST_TURN;
use nit_ai::tools::serve::{complete, unreviewed};
use nit_app::error::NitError;
use nit_app::store::home;

/// `nit mcp`: nit's code tools for any agent, as an MCP server on stdin and stdout. Each line
/// read is one JSON-RPC message, passed to the tools of the review this folder means (`repo`, or
/// the folder it runs in), or the one the agent chose with `review` (answered here: choosing
/// is the client's, since it is the address the messages go to that changes); each answer is one
/// line written. Nothing else goes to stdout.
///
/// Started where there is no review to serve (an app that starts its servers outside any
/// project, like Claude Desktop), it follows the review open in nit, and with none open it
/// stays up: it answers the handshake itself, and each call says how to choose a review.
///
/// # Errors
/// When nit can't be started, or stdout closes.
pub async fn mcp(repo: Option<PathBuf>) -> anyhow::Result<()> {
    let folder = match repo {
        Some(repo) => repo,
        None => std::env::current_dir()?,
    };
    let (hello, _) = connect_or_start().await?;
    let mut tools = None;
    // Why the folder's own review didn't open, said with every call until one is chosen.
    let mut why = String::new();
    match tools_address(&folder, None, None, None).await {
        Ok(served) => tools = Some(served),
        Err(e) => {
            // What failed, without the hint the CLI gives with it (run nit here): the call's
            // own answer says how to choose a review.
            let what: Vec<&str> = [Some(e.title.as_str()), e.detail.as_deref()]
                .into_iter()
                .flatten()
                .map(|t| t.trim_end_matches('.'))
                .collect();
            why = format!(" ({})", what.join(": "));
        }
    }
    let mut session = Session {
        folder,
        target: None,
        base: None,
        branch: None,
        tools,
        why,
        build: hello.build,
        version: None,
        http: reqwest::Client::new(),
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    loop {
        let line = match tokio::time::timeout(MCP_IDLE, lines.next_line()).await {
            Ok(Ok(Some(line))) => line,
            Ok(Err(e)) => return Err(e.into()),
            // An agent's finished session shouldn't keep a process alive for the rest of the day.
            Ok(Ok(None)) | Err(_) => break,
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // The revision the client speaks: in initialize's params, or from 2026-07-28 in every
        // request's _meta.
        let asked = message["params"]["protocolVersion"].as_str().or_else(|| {
            message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str()
        });
        if let Some(asked) = asked {
            session.version = Some(asked.to_owned());
        }
        // A caller that sent a progress token hears every few seconds that nit is still at it,
        // which also keeps it from giving up on a long first review.
        let token = message["params"]["_meta"]["progressToken"].clone();
        let mut notes = Vec::new();
        let answer = {
            let work = session.answer(message, &mut notes);
            tokio::pin!(work);
            let mut tick = tokio::time::interval(PROGRESS_EVERY);
            tick.tick().await;
            let mut ticks = 0u64;
            loop {
                tokio::select! {
                    answer = &mut work => break answer?,
                    _ = tick.tick(), if !token.is_null() => {
                        ticks += 1;
                        let seconds = ticks * PROGRESS_EVERY.as_secs();
                        let progress = json!({"jsonrpc": "2.0", "method": "notifications/progress",
                            "params": {"progressToken": token, "progress": ticks,
                                "message": format!("nit is still answering ({seconds}s)")}});
                        out.write_all(format!("{progress}\n").as_bytes()).await?;
                        out.flush().await?;
                    }
                }
            }
        };
        for line in notes.into_iter().chain(answer) {
            out.write_all(format!("{line}\n").as_bytes()).await?;
        }
        out.flush().await?;
    }
    Ok(())
}

/// How often a caller with a progress token hears that a call is still being answered.
const PROGRESS_EVERY: Duration = Duration::from_secs(3);
/// How long the bridge waits for a message before ending: the client starts another on demand.
const MCP_IDLE: Duration = Duration::from_mins(30);

/// What `nit mcp` keeps between messages: the review the tools answer for, and how to reach it.
struct Session {
    folder: PathBuf,
    /// The review the agent chose; none is the folder's branch.
    target: Option<String>,
    /// The folder comparison the agent chose: the base to diff against, and the branch the
    /// folder must have checked out. Both only apply when `target` is none.
    base: Option<String>,
    branch: Option<String>,
    tools: Option<Tools>,
    /// Why the folder's own review didn't open, said with every call until one is chosen.
    why: String,
    /// The nit behind these tools: when another build answers after a reconnect (nit was
    /// updated and restarted), its tools may differ, and the client is told to list them again.
    build: String,
    version: Option<String>,
    http: reqwest::Client,
}

impl Session {
    /// The answer to one message, if it wants one; notifications to send before it go in
    /// `notes`.
    async fn answer(
        &mut self,
        message: Value,
        notes: &mut Vec<Value>,
    ) -> anyhow::Result<Option<Value>> {
        let Self {
            folder,
            target,
            base,
            branch,
            tools,
            why,
            build,
            version,
            http,
        } = self;
        // A stream of notifications: the daemon answers each request once, and a changed tool
        // list reaches the client as notifications/tools/list_changed on stdout instead.
        if message["method"] == "subscriptions/listen" {
            return Ok(Some(json!({"jsonrpc": "2.0", "id": message["id"],
                "error": {"code": -32601, "message": "not supported: subscriptions/listen"}})));
        }
        let answer = if let Some(args) = review_call(&message) {
            let said = choose(folder, target, base, branch, tools, args).await;
            Some(
                reviewed(
                    &message,
                    said,
                    http,
                    tools.as_ref(),
                    version.as_deref(),
                    args,
                )
                .await,
            )
        } else {
            // No review yet: the one a page shows, once there is one.
            if tools.is_none() && message["method"] == "tools/call" {
                if let Ok(open) = tools_address(folder, Some("open"), None, None).await {
                    *target = Some("open".to_owned());
                    *base = None;
                    *branch = None;
                    *tools = Some(open);
                }
            }
            match tools {
                None => unreviewed(&message, crate::this_nit::VERSION, why),
                Some(served) => {
                    let mut answer = post(http, served, version.as_deref(), &message).await;
                    // The review was closed for idleness, or nit restarted: its tools have a
                    // new address.
                    if answer.is_none() {
                        let (hello, _) = connect_or_start().await?;
                        *tools = tools_address(
                            folder,
                            target.as_deref(),
                            base.as_deref(),
                            branch.as_deref(),
                        )
                        .await
                        .ok();
                        if hello.build != *build {
                            *build = hello.build;
                            notes.push(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
                        }
                        answer = match tools {
                            Some(served) => post(http, served, version.as_deref(), &message).await,
                            None => Some(unreviewed(&message, crate::this_nit::VERSION, why)),
                        };
                    }
                    answer.unwrap_or_else(|| unanswered(&message))
                }
            }
        };
        Ok(answer)
    }
}

/// The review tool's answer: the review chosen and its first turn whole (what it can break and
/// its CI too); or why it couldn't be chosen.
async fn reviewed(
    message: &Value,
    said: Result<String, String>,
    http: &reqwest::Client,
    tools: Option<&Tools>,
    version: Option<&str>,
    args: &Value,
) -> Value {
    let (text, error) = match (said, tools) {
        (Ok(text), Some(served)) => {
            let rest = first_turn(http, served, version, args, &message["params"]["_meta"]).await;
            (format!("{}\n\n{rest}", text.trim_end()), false)
        }
        (Ok(text), _) => (text, false),
        (Err(why), _) => (why, true),
    };
    json!({
        "jsonrpc": "2.0",
        "id": message["id"],
        "result": complete(
            message,
            json!({"content": [{"type": "text", "text": text}], "isError": error}),
        ),
    })
}

/// The error for a request the daemon didn't answer: a request must be answered even when
/// nit can't be reached.
fn unanswered(message: &Value) -> Option<Value> {
    message.get("id").map(|id| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32603, "message": "nit isn't answering"},
        })
    })
}

/// The arguments of a call to the `review` tool, which this client answers itself.
fn review_call(message: &Value) -> Option<&Value> {
    let params = &message["params"];
    (message["method"] == "tools/call" && params["name"] == "review")
        .then_some(&params["arguments"])
}

/// What the review tool says after the review it chose: what the change can break and its CI,
/// asked of the review's own tools together, so the first turn is one call.
async fn first_turn(
    http: &reqwest::Client,
    served: &Tools,
    version: Option<&str>,
    args: &Value,
    meta: &Value,
) -> String {
    let ask = |tool: &str| {
        let mut arguments = json!({});
        if let Some(detail) = args.get("detail") {
            arguments["detail"] = detail.clone();
        }
        let mut call = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}});
        // A client of 2026-07-28 says who it is in every request: these speak for it. Its
        // progress token is the review's own, answered here.
        if let Some(meta) = meta.as_object() {
            let mut meta = meta.clone();
            meta.remove("progressToken");
            call["params"]["_meta"] = Value::Object(meta);
        }
        call
    };
    let brief = post(http, served, version, &ask(FIRST_TURN))
        .await
        .flatten()
        .and_then(|a| {
            a["result"]["content"][0]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "nit didn't answer for the change.".into());
    let mut out = brief.trim_end().to_owned();
    out.push_str(
        "\n\nNext: diff {} for the whole change by importance, or diff {\"at\": \"path\"}; read {\"at\": \"path:line\"}; symbol {\"name\": \"x\", \"at\": \"path:line\", \"show\": [\"callers\"]}.",
    );
    out
}

/// A string argument of the `review` tool, trimmed; empty is left out.
fn argument(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Points the tools at the review `args.target` names (or says which they answer for now), and
/// says what it is and what else is open in nit. A folder (`~/code/app`, `/abs/path`) is a
/// repository to work in: its branch, and the pull requests and branches named after it; `base`
/// and `branch` compare its checked-out branch and check which branch is checked out. A review
/// that won't open leaves the tools where they were.
async fn choose(
    folder: &mut PathBuf,
    target: &mut Option<String>,
    base: &mut Option<String>,
    branch: &mut Option<String>,
    tools: &mut Option<Tools>,
    args: &Value,
) -> Result<String, String> {
    let asked = argument(args, "target");
    let asked_base = argument(args, "base");
    let asked_branch = argument(args, "branch");
    let (at, next) = match asked.as_deref() {
        Some(t) if t.starts_with(['/', '~', '.']) => {
            let path = match t.strip_prefix('~') {
                Some(rest) => home().join(rest.trim_start_matches('/')),
                None => folder.join(t),
            };
            if !path.is_dir() {
                return Err(format!("{t} isn't a folder on this machine."));
            }
            (path, None)
        }
        Some("here") => (folder.clone(), None),
        Some(t) => (folder.clone(), Some(t.trim_start_matches('#').to_owned())),
        None => (folder.clone(), target.clone()),
    };
    if next.is_some() && (asked_base.is_some() || asked_branch.is_some()) {
        let said = match (&asked_base, &asked_branch) {
            (Some(_), Some(_)) => "base and branch apply",
            (Some(_), None) => "base applies",
            _ => "branch applies",
        };
        return Err(format!(
            "{said} to a folder target, not a branch or pull request."
        ));
    }
    let (next_base, next_branch) = if next.is_some() {
        (None, None)
    } else {
        (asked_base, asked_branch)
    };
    let chosen = tools_address(
        &at,
        next.as_deref(),
        next_base.as_deref(),
        next_branch.as_deref(),
    )
    .await
    .map_err(said)?;
    *folder = at;
    *target = next;
    *base = next_base;
    *branch = next_branch;
    let review = chosen.review.clone();
    *tools = Some(chosen);
    let others = answered::<Reviews>(&Request::Reviews)
        .await
        .unwrap_or_default();
    Ok(review_text(&review, &others.reviews))
}

/// A refusal from the daemon in a sentence or three, for the agent to pass on.
fn said(e: NitError) -> String {
    [Some(e.title), e.detail, e.hint]
        .into_iter()
        .flatten()
        .map(|t| t.trim_end_matches('.').to_owned())
        .collect::<Vec<_>>()
        .join(". ")
        + "."
}

/// One review in a few words: `#2223 "Title" (pr-2223 into main)` or `feature into main`.
fn review_name(r: &ReviewSummary) -> String {
    let branches = format!("{} into {}", r.branch, r.base);
    match (r.pr, &r.title) {
        (Some(n), Some(title)) => format!("pull request #{n} \"{title}\" ({branches})"),
        _ => branches,
    }
}

/// How many changed files the review's answer lists by name.
const CHANGED_LISTED: usize = 60;

/// How much of a pull request's description the review tool shows.
const DESCRIPTION_CHARS: usize = 4000;

/// A pull request in the worktree that already had its branch: said, with what it holds.
fn reused_worktree(worktree: Option<&Worktree>) -> String {
    let Some(held) = worktree else {
        return String::new();
    };
    let count = |n: usize, one: &str| {
        (n > 0).then(|| format!("{n} {one}{}", if n == 1 { "" } else { "s" }))
    };
    let files: Vec<String> = [
        count(held.uncommitted, "uncommitted file"),
        count(held.untracked, "untracked file"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let held = if files.is_empty() {
        "nothing uncommitted or untracked".to_owned()
    } else {
        format!("{}, read as part of the change", files.join(" and "))
    };
    format!("It is using the worktree that already has this branch, not one nit made: it holds {held}.\n")
}

/// What the agent is told of the review the tools now answer for, and of the others open in nit.
fn review_text(review: &Described, others: &[ReviewSummary]) -> String {
    let this = &review.summary;
    let (branch, base) = (&this.branch, &this.base);
    let mut out = format!(
        "The tools answer for {}, in {}.\n",
        review_name(this),
        this.folder.display()
    );
    out.push_str(&reused_worktree(review.worktree.as_ref()));
    let _ = match review.files {
        0 => writeln!(
            out,
            "It has no changes: {branch} has nothing {base} doesn't. Point the tools at a pull request or branch with target."
        ),
        files => {
            let noun = if files == 1 { "file" } else { "files" };
            let pr = if this.pr.is_none() {
                " No pull request, so no description or CI."
            } else {
                ""
            };
            writeln!(out, "{files} {noun} changed.{pr}")
        }
    };
    if !review.changed.is_empty() {
        out.push('\n');
        for f in review.changed.iter().take(CHANGED_LISTED) {
            let how = match (f.how, &f.from, &f.before) {
                (How::Renamed, Some(from), _) => format!(", renamed from {from}"),
                (How::New, _, Some(newest)) => {
                    let newest = newest.rsplit('/').next().unwrap_or(newest);
                    format!(", new, dated before {base}'s newest {newest}")
                }
                (How::New, ..) => ", new".to_owned(),
                (How::Deleted, ..) => ", deleted".to_owned(),
                _ => String::new(),
            };
            let _ = writeln!(out, "  {}  +{} -{}{how}", f.path, f.add, f.del);
        }
        if review.changed.len() > CHANGED_LISTED {
            let _ = writeln!(out, "  …and {} more", review.changed.len() - CHANGED_LISTED);
        }
    }
    if let Some(description) = review
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        let cut = description
            .char_indices()
            .nth(DESCRIPTION_CHARS)
            .map_or(description, |(at, _)| &description[..at]);
        let more = if cut.len() < description.len() {
            "\n…(cut; the rest is on GitHub)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "\nIts description, to check the change against:\n{cut}{more}"
        );
    }
    if let Some(behind) = &review.behind {
        let _ = writeln!(out, "Its checkout is behind: {behind}");
    }
    let mut rest: Vec<String> = Vec::new();
    for o in others
        .iter()
        .filter(|o| o.folder != this.folder || o.base != this.base)
    {
        let shown = if o.pages > 0 { ", open in a page" } else { "" };
        // Two of nit's reviews can read the same (one folder and base, opened twice): one line.
        let line = format!("- {}{shown}", review_name(o));
        if !rest.contains(&line) {
            rest.push(line);
        }
    }
    if !rest.is_empty() {
        let _ = write!(out, "\nAlso open in nit:\n{}\n", rest.join("\n"));
    }
    out
}

/// The standing tools of the review `target` names in `cwd` (none: `cwd`'s own branch against
/// `base`, and it must be on `branch` when given), or the daemon's explained refusal.
async fn tools_address(
    cwd: &Path,
    target: Option<&str>,
    base: Option<&str>,
    branch: Option<&str>,
) -> Result<Tools, NitError> {
    let asked = Request::Mcp {
        cwd: cwd.to_owned(),
        target: target.map(str::to_owned),
        base: base.map(str::to_owned),
        branch: branch.map(str::to_owned),
    };
    answered(&asked).await.map_err(|e| {
        e.downcast::<NitError>()
            .unwrap_or_else(|e| NitError::new(format!("nit isn't answering: {e}"), None, None))
    })
}

/// One message to the tools: `Some(None)` when it was heard and needs no answer (a
/// notification), `None` when the tools aren't there.
async fn post(
    http: &reqwest::Client,
    Tools { url, token, .. }: &Tools,
    version: Option<&str>,
    message: &Value,
) -> Option<Option<Value>> {
    let mut request = http
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(message);
    if let Some(version) = version.filter(|_| message["method"] != "initialize") {
        request = request.header("mcp-protocol-version", version);
    }
    // From protocol 2026-07-28 a request says over HTTP what it is (SEP-2243): its method, and
    // the tool or prompt it names. nit's names are plain ASCII, so they go as they are.
    if let Some(method) = message["method"].as_str() {
        request = request.header("mcp-method", method);
        if let Some(name) = message["params"]["name"].as_str().filter(|n| n.is_ascii()) {
            if matches!(method, "tools/call" | "prompts/get") {
                request = request.header("mcp-name", name);
            }
        }
    }
    let response = request.send().await.ok()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return None;
    }
    Some(response.json().await.ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_review_tool_is_answered_here() {
        let call = |name: &str| {
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": name, "arguments": {"target": "2223"}}})
        };
        assert_eq!(review_call(&call("review")).unwrap()["target"], "2223");
        assert!(review_call(&call("diff")).is_none());
        assert!(review_call(&json!({"method": "tools/list"})).is_none());
    }

    fn described(v: Value) -> Described {
        serde_json::from_value(v).unwrap()
    }

    fn listed(v: Value) -> ReviewSummary {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_agent_is_told_which_review_the_tools_answer_for_and_what_else_is_open() {
        let pr = json!({"folder": "/src/app-fix", "branch": "fix", "base": "main", "pr": 2223,
            "title": "Clear fields", "files": 4, "behind": null, "pages": 0});
        let other = listed(
            json!({"folder": "/src/app", "branch": "main", "base": "origin/main",
            "pr": null, "title": null, "pages": 1}),
        );
        let text = review_text(&described(pr.clone()), &[listed(pr.clone()), other.clone()]);
        assert!(text.starts_with(
            "The tools answer for pull request #2223 \"Clear fields\" (fix into main), in /src/app-fix.\n4 files changed.\n"
        ), "{text}");
        assert!(
            text.contains("Also open in nit:\n- main into origin/main, open in a page\n"),
            "{text}"
        );
        assert!(
            !text.contains("- pull request #2223"),
            "the current one isn't listed again"
        );
        assert!(!text.contains("Its description"), "none given: {text}");
        let mut with = pr.clone();
        with["description"] = json!("  Fixes #12: clears the fields on save.\n");
        assert!(review_text(&described(with.clone()), &[]).contains(
            "\nIts description, to check the change against:\nFixes #12: clears the fields on save.\n"
        ));
        with["description"] = json!("x".repeat(DESCRIPTION_CHARS + 5));
        assert!(review_text(&described(with), &[]).contains("…(cut; the rest is on GitHub)"));
        let twice = review_text(&described(pr), &[other.clone(), other]);
        assert_eq!(
            twice.matches("- main into origin/main").count(),
            1,
            "{twice}"
        );
        let changed = described(
            json!({"folder": "/src/app-fix", "branch": "fix", "base": "main", "files": 2,
            "changed": [
                {"path": "src/a.ts", "from": null, "add": 32, "del": 3, "how": "changed"},
                {"path": "src/b.ts", "from": "src/old.ts", "add": 1, "del": 0, "how": "renamed"},
                {"path": "db/m/20261117_late.sql", "from": null, "add": 9, "del": 0, "how": "new",
                    "before": "db/m/20261118_newest.sql"}
            ]}),
        );
        let text = review_text(&changed, &[]);
        assert!(
            text.contains("\n  src/a.ts  +32 -3\n  src/b.ts  +1 -0, renamed from src/old.ts\n"),
            "{text}"
        );
        // A migration dated before the base's newest runs out of order.
        assert!(
            text.contains("  db/m/20261117_late.sql  +9 -0, new, dated before main's newest 20261118_newest.sql\n"),
            "{text}"
        );

        // A worktree that already has the branch may be an agent's, with files of yours in it: nit
        // says it isn't its own.
        let reused = described(
            json!({"folder": "/src/.claude/worktrees/x", "branch": "fix", "base": "main",
            "files": 1, "worktree": {"uncommitted": 1, "untracked": 2}}),
        );
        let text = review_text(&reused, &[]);
        assert!(
            text.contains("It is using the worktree that already has this branch, not one nit made: it holds 1 uncommitted file and 2 untracked files, read as part of the change.\n"),
            "{text}"
        );
        let clean = described(
            json!({"folder": "/x", "branch": "fix", "base": "main", "files": 1,
            "worktree": {"uncommitted": 0, "untracked": 0}}),
        );
        assert!(review_text(&clean, &[])
            .contains("not one nit made: it holds nothing uncommitted or untracked.\n"));
        assert!(!review_text(&changed, &[]).contains("worktree that already"));

        let empty = described(
            json!({"folder": "/src/app", "branch": "main", "base": "origin/main",
            "files": 0, "behind": "it has commits of yours"}),
        );
        let text = review_text(&empty, &[]);
        assert!(
            text.contains("It has no changes: main has nothing origin/main doesn't."),
            "{text}"
        );
        assert!(
            text.contains("Its checkout is behind: it has commits of yours"),
            "{text}"
        );
    }

    #[test]
    fn a_refusal_reads_as_sentences() {
        let e = NitError::new(
            "That pull request is in a/b",
            Some("This is a clone of c/d.".into()),
            Some("Run nit inside a clone of a/b.".into()),
        );
        assert_eq!(
            said(e),
            "That pull request is in a/b. This is a clone of c/d. Run nit inside a clone of a/b."
        );
    }
}
