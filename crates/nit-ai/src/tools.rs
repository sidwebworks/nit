//! nit's tools for an agent (guidelines, a file's diff, search, and what nit knows about the
//! code: definitions, references, callers, types, outlines, the diff by syntax), served over MCP
//! on nit's own server at `/mcp/<token>`, one random token per run. The path names the token and
//! the Authorization header repeats it, so only that run can call its tools, and they stop
//! answering when the run ends. `nit mcp` serves the same tools to any agent, for as long as the
//! review is open.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, GetPromptRequestParams,
    GetPromptResponse, GetPromptResult, Implementation, ListPromptsResult, ListToolsResult,
    PaginatedRequestParams, Prompt, PromptMessage, PromptsCapability, Role, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{json, Value};

use crate::coreview::file_diff;
use crate::guidelines::{guideline_text, is_guideline_file, Guidelines};

/// What the tools read: the review's warm file index, its patch, and its reading of the code.
#[async_trait]
pub trait Engine: Send + Sync {
    async fn grep(&self, query: &str, regex: bool) -> String;
    async fn multi_grep(&self, patterns: &[String], constraints: Option<&str>) -> String;
    async fn find(&self, query: &str) -> String;
    /// A code question, answered as the page's own request is.
    async fn intel(
        self: Arc<Self>,
        what: &str,
        query: HashMap<String, String>,
    ) -> Result<Value, String>;
    /// The review's patch as it is now.
    async fn patch(&self) -> Arc<String>;
    /// The pull request as the page has it (`GitHubState`): its checks and their annotations.
    async fn github(&self) -> Value;
    /// The errors the change introduces, as the language servers see them (`errors`, `other`,
    /// `unanswered`, `notes`, `cantTell`); null where there are none to ask.
    async fn introduced(&self) -> Value {
        Value::Null
    }
    /// The branch under review and its base, for saying a review has no changes.
    fn scope(&self) -> (String, String);
    /// The checkout `read_file` reads.
    fn root(&self) -> &Path;
    /// Adds an agent's comments to the review as drafts the reviewer has to accept, and says what
    /// became of each.
    async fn comment(&self, comments: &[crate::comments::Comment]) -> Result<String, String> {
        let _ = comments;
        Err("this review takes no comments".into())
    }
    /// The reviewer's comments for the agent to work through ([`crate::desk::brief`]); with
    /// `wait`, waits a while for one when none is open.
    async fn open_comments(&self, wait: bool) -> Result<String, String> {
        let _ = wait;
        Err("this review has no comments for you".into())
    }
    /// The agent's answer to the comment `id`.
    async fn reply(&self, id: &str, body: &str) -> Result<String, String> {
        let _ = (id, body);
        Err("this review has no comments for you".into())
    }
}

/// What one run's tools read.
pub struct Toolset {
    /// The patch the run was given, for `file_diff`. None reads the patch as it is now: the
    /// standing tools of `nit mcp`, which outlive any one patch.
    pub patch: Option<Arc<String>>,
    /// The guidelines `read_guideline` serves. None for the reading guide, which gets only
    /// `file_diff`, and for the standing tools.
    pub guidelines: Option<Guidelines>,
}

/// The one tool nit serves. Its operations are named in the call (`op`), so an agent carries
/// one short catalog instead of a schema for each; an operation's full usage is its `help`.
pub const TOOL: &str = "code";

/// The skills that teach an agent when and how to use the tools, by name, as Claude Code reads
/// them. `nit mcp skill` installs them, and the standing tools serve them as prompts.
pub const SKILLS: [(&str, &str); 5] = [
    (
        "nit-review-pr",
        include_str!("skills/nit-review-pr/SKILL.md"),
    ),
    (
        "nit-what-breaks",
        include_str!("skills/nit-what-breaks/SKILL.md"),
    ),
    (
        "nit-ci-to-diff",
        include_str!("skills/nit-ci-to-diff/SKILL.md"),
    ),
    (
        "nit-library-source",
        include_str!("skills/nit-library-source/SKILL.md"),
    ),
    ("nit-pr-body", include_str!("skills/nit-pr-body/SKILL.md")),
];

/// The files beside a skill's SKILL.md, which it names and an agent reads when it needs them:
/// (skill, path in the skill's folder, text).
pub const SKILL_FILES: [(&str, &str, &str); 3] = [
    (
        "nit-review-pr",
        "structure.md",
        include_str!("skills/nit-review-pr/structure.md"),
    ),
    (
        "nit-what-breaks",
        "examples.md",
        include_str!("skills/nit-what-breaks/examples.md"),
    ),
    (
        "nit-ci-to-diff",
        "examples.md",
        include_str!("skills/nit-ci-to-diff/examples.md"),
    ),
];

/// Every file of the skill `name`, SKILL.md first: (path in its folder, text).
#[must_use]
pub fn skill_files(name: &str) -> Vec<(&'static str, &'static str)> {
    let skill = SKILLS.iter().filter(|(n, _)| *n == name);
    let rest = SKILL_FILES.iter().filter(|(n, ..)| *n == name);
    skill
        .map(|(_, text)| ("SKILL.md", *text))
        .chain(rest.map(|(_, path, text)| (*path, *text)))
        .collect()
}

/// A skill's description and its body, without the frontmatter.
fn skill_parts(skill: &str) -> (&str, &str) {
    let front = skill.strip_prefix("---\n").unwrap_or(skill);
    let (front, body) = front.split_once("\n---\n").unwrap_or(("", skill));
    let description = front
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap_or_default();
    (description, body.trim_start())
}

/// A skill as a prompt: its description, and its body followed by the files beside it, each
/// under its name, since a client can't read files beside a prompt.
fn skill_prompt(name: &str, skill: &'static str) -> (&'static str, String) {
    let (description, body) = skill_parts(skill);
    let mut text = body.to_owned();
    for (path, file) in skill_files(name).into_iter().skip(1) {
        let _ = write!(text, "\n---\n\n# {path} (beside SKILL.md)\n\n{file}");
    }
    (description, text)
}

/// What the standing tools tell an agent when it connects.
const INSTRUCTIONS: &str = "Use for any code review: \"review this PR/branch/change\", \"is this ready to merge\", \"what does this break\", writing a PR description. Call review first, before git diff: it returns the changed files plus what a diff does not show: migrations dated out of order, SQL functions restated with their real difference, specs and code that read a status or message the change alters, the repository's rules for the changed files, and CI. Then diff instead of git diff, read instead of cat, search and symbol instead of grep. comment puts your findings in nit as drafts, when you are asked to. Asked to work through the reviewer's comments in nit: comments lists them, reply answers each once you've changed the code, and comments again waits for the next. Places are path:line in answers and inputs.";

/// Search, and what nit knows about the code.
const CODE: [&str; 13] = [
    "checks",
    "source",
    "read_file",
    "grep",
    "multi_grep",
    "find_files",
    "definition",
    "references",
    "callers",
    "hover",
    "outline",
    "semantic_diff",
    "blast_radius",
];

/// Each operation: how the catalog shows it (its arguments, optional ones in brackets, and a
/// few words where the name doesn't say it), and its full usage.
const OPS: [(&str, &str, &str); 17] = [
    (
        "review",
        "review [target]: which review: PR, branch, folder, open, here",
        "Which review the other ops answer for: its pull request or branch, base, folder, changed files and a pull request's description, and the other reviews open in nit. With `target` it switches first: a pull request number or URL (checked out in a worktree of its own, never the branch you are on, or in the worktree that already has its branch, which the answer then says with how many uncommitted and untracked files it holds; brought up to the pull request's head when nothing of yours would be lost; it says when it was left behind), a branch (compared with its base, in the worktree that has it or one of its own, as for a pull request), a repository folder (`~/code/app`: its branch, and the pull requests and branches you name after it), \"open\" for the review shown in nit right now, or \"here\" for the branch of the folder nit mcp runs in. Started outside any repository (Claude Desktop), the tools follow the review open in nit, and a pull request's URL opens in the clone nit has reviewed that repository in. The tools keep answering for it until you switch again.",
    ),
    (
        "blast_radius",
        "blast_radius: start here; what the change can break, with call sites",
        "What this change can break, in one call, by the kind of change: first, any new dated file (a migration) that sorts before the newest of its folder on the base; then every function or type it changes or removes that code it doesn't touch still uses, most used first, as CSV. `change` says what changed: `signature` (its uses, listed, are what can break), `returns` (callers that use what it returns, listed), `throws` (a thrown or rejected value: what reads it is listed instead of callers: lines that check its status, match its message, catch its class, and the specs (OpenAPI, JSON schema) that declare it), `literal` (a string others may match: where it is matched, code, tests and specs), `body` (inside its body only: uses counted, not listed). uses and files count untouched lines, import lines included; `note` is `removed` when the declaration is gone, `by-name` when another declaration shares the name and no import settles which, `by-string` for a SQL function or view the change alters or a migration restates, whose uses are lines of SQL that name it and JavaScript or TypeScript string literals that are exactly its name, `exact` when a language server found the uses. Then the first few rows' call sites or readers (a file's import line only when it has no other use), and the changed declarations nothing else uses. Start a review here; then read the call sites with read_file, all of one name's uses with references, and exact callers with callers.",
    ),
    (
        "checks",
        "checks: the PR's CI, failures first, with the lines they flag",
        "The pull request's checks on its head commit, failures first, each failing one with the annotations it left on lines (lint and test errors, `path:line`) and how to read its log. Read it early: a red check is often the one real problem.",
    ),
    (
        "semantic_diff",
        "semantic_diff path: real changes; formatting and moved blocks set aside",
        "One changed file compared by syntax: the hunks that only reformat (reflowed calls, trailing commas, reordered imports) and the blocks that only moved, with where from and to, listed to skip; then the real changes' lines with the changed tokens marked. For a SQL file, each `CREATE OR REPLACE` function or view the change touches is also diffed against the definition it replaces (the newest earlier one by the files' dates, as the base has it), or said to be new. Read it instead of file_diff for a refactor, a reformatted file or a migration that restates a function.",
    ),
    ("file_diff", "file_diff path: one file's raw diff", "The diff of one file in this change, as git shows it. semantic_diff is usually the better read: it sets aside formatting and moved blocks."),
    (
        "read_file",
        "read_file path [start end]: numbered lines; use instead of sed or cat",
        "Read a file of the checkout as it is now, with its line numbers: all of it, or lines `start` to `end` (1-based, inclusive). This is the way to read code: find the place with blast_radius, outline or definition, then read the lines around it. Guideline files (AGENTS.md, CLAUDE.md, .claude/rules/) are not served: their rules come from the base branch, through read_guideline.",
    ),
    (
        "outline",
        "outline path: a file's declarations with their lines",
        "A file's declarations (functions, types, methods, constants) with their lines. Cheaper than reading the file to find where something is.",
    ),
    (
        "definition",
        "definition path line name [old]: its declaration, through imports",
        "Where the identifier `name` on `line` of `path` is declared, followed through imports, renames and re-exports, with the declaration's first lines. `old: true` when the line is in the file as it was before the change. A line that doesn't have the name is answered for the nearest that does. Exact from the language server installed for the file (nit starts one that runs nothing of the branch's own on the first question), else nit's own reading of imports and syntax; a line after the answer says which server is loading or off, and why.",
    ),
    (
        "references",
        "references name: every use in code, this change's lines first",
        "Every use of the identifier `name` in the repo, in code only (not comments or strings), split into lines this change touches and lines it doesn't, as `line  text` under each file. Use it before changing a function's contract, and when callers has no language server.",
    ),
    (
        "callers",
        "callers path line name: who calls it",
        "The functions that call the function `name` on `line` of `path`, with each caller's first lines: exact, from the language server installed for the file, which nit starts on the first question unless it runs the branch's build files or was added in config.toml. While it loads, or without one, its uses by nit's reading (as references) in files of the same language, calls first, and a line saying why: ask again once it has loaded.",
    ),
    (
        "hover",
        "hover path line name: type, signature and docs",
        "The type and documentation of the identifier `name` on `line` of `path`: the language server's, or the declaration's signature and doc comment by nit's reading.",
    ),
    (
        "grep",
        "grep query [regex]: [def] marked; constraints first: *.ts dir/ !test/",
        "Search file contents for a literal (`getOAuthConfig`, or a quoted string, tried in the other quotes when it isn't found as written). Constraints go first, space-separated: `*.ts`, `*.{ts,tsx}`, a directory like `packages/api/`, a file like `src/occt.cc`, or an exclusion like `!test/`: `packages/ee/ clientId`. `regex: true` only when you need alternation or anchors. Results are by file, definitions marked [def]. For a name, references is better: it skips comments and strings.",
    ),
    (
        "multi_grep",
        "multi_grep patterns [constraints]: any of several literals",
        "Search for any of 1 to 12 literal `patterns` at once (OR), such as one name's variants: `['clientId', 'client_id', 'CLIENT_ID']`. `constraints` are file constraints: `*.ts`, `src/`, `!test/`. One call instead of several greps: it starts with each pattern's count (\"none\" too), and each line says which patterns it holds, grouped by file. Ask the questions a change raises together: who matches a message, who checks a status, who catches a class.",
    ),
    (
        "source",
        "source package [path|query]: a dependency's own code, at the version used",
        "A dependency's own source, to check a claim against the code that makes it (what a function throws, a default, a fallback): the copy this checkout has installed (node_modules, the cargo registry, Go's module cache, a virtualenv) at the version it uses, else, when Settings allows it, the package's repository cloned at that version's tag. `package` is a name, with an ecosystem when the checkout's isn't meant (`npm:`, `cargo:`, `go:`, `pypi:`) and a version if you want one (`inngest@3.21.0`). With `query`: the lines that contain it. With `path`: that file's lines, numbered (`start` and `end` for a range). With neither: where it is and its top level.",
    ),
    (
        "find_files",
        "find_files query: fuzzy file name or path",
        "Find files by (fuzzy) name or path when you don't have an identifier to grep for: `oauth token`, `integration-id.ts`.",
    ),
    (
        "read_guideline",
        "read_guideline path",
        "Read one of the project's guidelines in full, as it is on the base branch (a path from the <guidelines> list).",
    ),
    (
        "read_skill",
        "read_skill name [path]",
        "Read one of the reviewer's skills listed in <skills>: its SKILL.md, or with `path` a file inside its folder that the SKILL.md names (a rule, an example). A repository's skill is read as the base branch has it.",
    ),
];

impl Toolset {
    /// The tools `nit mcp` serves to any agent.
    #[must_use]
    pub fn standing() -> Self {
        Self {
            patch: None,
            guidelines: None,
        }
    }

    /// Whether these are the standing tools, which choose their review and serve the skills.
    fn is_standing(&self) -> bool {
        self.patch.is_none() && self.guidelines.is_none()
    }

    /// The operations this run offers.
    fn ops(&self) -> Vec<&'static str> {
        let mut ops = vec!["file_diff"];
        if self.guidelines.is_some() {
            ops.push("read_guideline");
        }
        if self.guidelines.is_some() || self.patch.is_none() {
            ops.extend(CODE);
        }
        // Only the standing tools choose their review (`nit mcp` answers the op itself).
        if self.is_standing() {
            ops.push("review");
        }
        ops
    }

    /// The tools this run offers: one job each (`surface.rs`). The standing tools also keep
    /// the one `code` tool of before for this release.
    fn surface(&self) -> Vec<&'static crate::surface::Def> {
        let names: &[&str] = if self.is_standing() {
            &[
                "review", "impact", "diff", "read", "symbol", "search", "checks", "source",
                "comment", "comments", "reply",
            ]
        } else if self.guidelines.is_some() {
            &[
                "impact",
                "diff",
                "read",
                "symbol",
                "search",
                "checks",
                "source",
                "guideline",
            ]
        } else {
            &["diff"]
        };
        crate::surface::DEFS
            .iter()
            .filter(|d| names.contains(&d.name))
            .collect()
    }

    /// The names of the tools [`Self::tools`] lists, for an agent's allow list: a name it isn't
    /// served is no use, and one it is served but isn't allowed is refused at every call.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.tools()
            .into_iter()
            .map(|t| t.name.into_owned())
            .collect()
    }

    /// The list a client gets: the same, call after call.
    fn tools(&self) -> Vec<Tool> {
        let mut out: Vec<Tool> = self
            .surface()
            .into_iter()
            .map(crate::surface::tool)
            .collect();
        if self.is_standing() {
            out.push(self.tool());
        }
        out
    }

    /// The one `code` tool of before: the catalog of this run's operations, in [`OPS`]' order.
    fn tool(&self) -> Tool {
        let ops = self.ops();
        let offered = || OPS.iter().filter(|(op, ..)| ops.contains(op));
        let catalog: Vec<&str> = offered().map(|(_, line, _)| *line).collect();
        let description = format!(
            "Going after this release: use review, impact, diff, read, symbol, search, checks and source. The old single tool for the same operations: {{op, ...args}}, or {{ops: [...]}} for several; op help name=<op> for usage.\n{}",
            catalog.join("\n")
        );
        let mut names: Vec<&str> = offered().map(|(op, ..)| *op).collect();
        names.push("help");
        let text = json!({"type": "string"});
        let input = json!({
            "type": "object",
            "properties": {
                "op": {"type": "string", "enum": names},
                "path": text, "name": text, "query": text, "constraints": text, "target": text, "package": text,
                "line": {"type": "integer"}, "start": {"type": "integer"}, "end": {"type": "integer"},
                "old": {"type": "boolean"}, "regex": {"type": "boolean"},
                "patterns": {"type": "array", "items": text},
                "ops": {"type": "array"}, "scope": {}, "tests": {"type": "boolean"},
                "limit": {"type": "integer"}, "offset": {"type": "integer"},
                "detail": {"enum": ["brief", "normal", "full"]}, "kinds": {},
            },
        });
        // Only reads: a client that reads the hints may run it without asking, and in parallel.
        // `checks` and `source` reach GitHub and package registries: not a closed world.
        // (destructive and idempotent hints mean nothing beside read-only, per the spec.)
        let hints = rmcp::model::ToolAnnotations::new()
            .read_only(true)
            .open_world(true);
        Tool::new(
            TOOL,
            description,
            Arc::new(input.as_object().cloned().unwrap_or_default()),
        )
        .annotate(hints)
    }

    /// What `help` says: one operation's full usage, or the catalog again.
    fn help(&self, name: Option<&str>) -> String {
        let ops = self.ops();
        let offered = || OPS.iter().filter(|(op, ..)| ops.contains(op));
        if name == Some("options") {
            return OPTIONS.to_owned();
        }
        if let Some((_, line, usage)) = offered().find(|(op, ..)| Some(*op) == name) {
            return format!("{line}\n{usage}");
        }
        let mut lines: Vec<&str> = offered().map(|(_, line, _)| *line).collect();
        if self.is_standing() {
            lines.push("To add draft comments in nit: the comment tool.");
        }
        lines.join("\n")
    }
}

/// What `nit mcp` answers itself while no review is chosen (started outside a repository, with
/// none open in nit): the handshake, the tool and the prompts as the standing tools list them,
/// and for any call, `why` there is no review and how to choose one. `None` for a notification.
#[must_use]
pub fn unreviewed(message: &Value, version: &str, why: &str) -> Option<Value> {
    let id = message.get("id")?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {"listChanged": true}, "prompts": {}},
            "serverInfo": {"name": "nit", "version": version},
            "instructions": INSTRUCTIONS,
        }),
        // Protocol 2026-07-28 opens with this in place of initialize.
        "server/discover" => json!({
            "supportedVersions": SUPPORTED_VERSIONS,
            "capabilities": {"tools": {"listChanged": true}, "prompts": {}},
            "serverInfo": {"name": "nit", "version": version},
            "instructions": INSTRUCTIONS,
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": Toolset::standing().tools()}),
        "prompts/list" => json!({"prompts": SKILLS.iter().map(|(name, skill)| {
            json!({"name": name, "description": skill_parts(skill).0})
        }).collect::<Vec<_>>()}),
        "prompts/get" => match SKILLS.iter().find(|(name, _)| params["name"] == *name) {
            Some((name, skill)) => {
                let (description, body) = skill_prompt(name, skill);
                json!({"description": description, "messages": [
                    {"role": "user", "content": {"type": "text", "text": body}}
                ]})
            }
            None => {
                return Some(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": -32602, "message": "no such prompt"}}));
            }
        },
        "tools/call" => json!({"isError": true, "content": [{"type": "text", "text": format!(
            "No review is chosen yet{why}. Call review first with a target: a repository folder ({{\"target\": \"~/code/app\"}}), a pull request's URL, or, once a folder is chosen, a pull request number or a branch. Or open one in nit: the tools answer for the review it shows."
        )}]}),
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "method not found"}}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": complete(message, result)}))
}

/// The protocol revisions nit's tools speak, as `server/discover` lists them.
pub const SUPPORTED_VERSIONS: [&str; 5] = [
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];

/// Whether a message is of protocol 2026-07-28 or later: it says so in its `_meta`.
#[must_use]
pub fn modern(message: &Value) -> bool {
    message["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"]
        .as_str()
        .is_some_and(|v| v >= "2026-07-28")
}

/// A result as the message's revision writes it: from 2026-07-28 it says it is complete, and
/// what a client may keep says for how long and for whom. nit's is never kept: an update or a
/// chosen review changes it.
#[must_use]
pub fn complete(message: &Value, mut result: Value) -> Value {
    if modern(message) {
        if let Some(r) = result.as_object_mut() {
            r.insert("resultType".into(), json!("complete"));
            let method = message["method"].as_str().unwrap_or_default();
            if matches!(method, "server/discover" | "tools/list" | "prompts/list") {
                r.insert("ttlMs".into(), json!(0));
                r.insert("cacheScope".into(), json!("private"));
            }
        }
    }
    result
}

/// The runs whose tools are being served, by token.
#[derive(Default, Clone)]
pub struct Runs(Arc<Mutex<HashMap<String, Arc<Toolset>>>>);

/// A run's tools, served until this is dropped.
pub struct Opened {
    pub token: String,
    runs: Runs,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.runs.lock().remove(&self.token);
    }
}

impl Runs {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Toolset>>> {
        // A map of tool sets: still sound after a panic elsewhere.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn open(&self, tools: Toolset) -> Opened {
        let token = nit_app::id::new_token();
        self.lock().insert(token.clone(), Arc::new(tools));
        Opened {
            token,
            runs: self.clone(),
        }
    }

    fn get(&self, token: &str) -> Option<Arc<Toolset>> {
        self.lock().get(token).cloned()
    }
}

/// One MCP request for the run `token` names. Stateless: nothing outlives the request, so a
/// closed run's tools answer nothing. With `locked`, the tools are listed and every call is
/// answered with it: the agent that asked is who can tell the person why.
pub async fn serve(
    runs: &Runs,
    token: &str,
    engine: Arc<dyn Engine>,
    version: &'static str,
    locked: Option<String>,
    req: Request<Body>,
) -> Response {
    let bearer = format!("Bearer {token}");
    let authorized = req
        .headers()
        .get(header::AUTHORIZATION)
        .is_some_and(|h| h.as_bytes() == bearer.as_bytes());
    let Some(tools) = runs.get(token).filter(|_| authorized) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let handler = Handler {
        tools,
        engine,
        version,
        locked,
    };
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    service.handle(req).await.map(Body::new)
}

#[derive(Clone)]
struct Handler {
    tools: Arc<Toolset>,
    engine: Arc<dyn Engine>,
    /// nit's version, as the binary knows it.
    version: &'static str,
    /// Why no call is answered, when none is.
    locked: Option<String>,
}

/// The most a tool says, in characters: the agent's context is the limit. A file's diff gets
/// more room than an answer the agent can narrow. Three answers together (review's first turn)
/// stay under the 50,000 characters past which Claude Code moves a result into a file.
const MOST_DIFF: usize = 40_000;
const MOST: usize = 15_000;
/// The most a whole answer of several parts says.
pub(crate) const MOST_ANSWER: usize = 45_000;
/// The most places listed under one heading, unless the caller asks for another `limit`.
const MOST_PLACES: usize = 40;

/// How brief an answer is: `brief` lists files with a count, `full` every place and every row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Detail {
    Brief,
    #[default]
    Normal,
    Full,
}

/// How the caller wants an answer shaped, from options any op takes: `scope` (path prefixes or
/// `*.ext`, `!` to leave out), `tests` (false leaves test files out), `limit` and `offset` for
/// the places under each heading, `detail` (brief, normal, full), and for `blast_radius` `kinds`
/// (which kinds of change to list).
#[derive(Debug, Clone, Default)]
struct Shape {
    scope: Vec<String>,
    no_tests: bool,
    limit: Option<usize>,
    offset: usize,
    detail: Detail,
    kinds: Vec<String>,
}

tokio::task_local! {
    /// The shape of the answer being written: the places formatter reads it.
    static SHAPE: Shape;
}

impl Shape {
    fn of(args: &Value) -> Self {
        let list = |v: &Value| -> Vec<String> {
            match v {
                Value::String(s) => s.split_whitespace().map(str::to_owned).collect(),
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                _ => Vec::new(),
            }
        };
        let count = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok());
        Self {
            scope: list(&args["scope"]),
            no_tests: args["tests"] == false,
            limit: count(&args["limit"]).filter(|n| *n > 0),
            offset: count(&args["offset"]).unwrap_or(0),
            detail: match args["detail"].as_str() {
                Some("brief") => Detail::Brief,
                Some("full") => Detail::Full,
                _ => Detail::Normal,
            },
            kinds: list(&args["kinds"]),
        }
    }

    /// Whether a place in `path` is listed.
    fn keeps(&self, path: &str) -> bool {
        let fits = |rule: &str| match rule.strip_prefix("*.") {
            Some(ext) => path.ends_with(&format!(".{ext}")),
            None => path.starts_with(rule) || path == rule,
        };
        let (out, within): (Vec<&String>, Vec<&String>) =
            self.scope.iter().partition(|r| r.starts_with('!'));
        let tests = self.no_tests
            && nit_repo::categories::category_by_path(path)
                == Some(nit_app::types::FileCategory::Test);
        !tests
            && !out.iter().any(|r| fits(&r[1..]))
            && (within.is_empty() || within.iter().any(|r| fits(r)))
    }

    /// `answer` narrowed: every list of places to the files kept, and `blast_radius`'s rows to
    /// the kinds asked for and the files kept.
    fn narrow(&self, answer: &mut Value) {
        match answer {
            Value::Array(items) => {
                items.retain(|item| {
                    let path = item["path"].as_str();
                    let kept = path.is_none_or(|p| self.keeps(p));
                    let kind = self.kinds.is_empty()
                        || item["change"].as_array().is_none_or(|c| {
                            c.iter().any(|k| self.kinds.iter().any(|w| k == w.as_str()))
                        });
                    kept && kind
                });
                for item in items.iter_mut() {
                    self.narrow(item);
                }
            }
            Value::Object(map) => map.values_mut().for_each(|v| self.narrow(v)),
            _ => {}
        }
    }
}

/// `text` within `most` characters, saying so when it was cut.
/// `text`, cut at `most` characters with a line saying how to get the `rest`.
pub(crate) fn capped(text: &str, most: usize, rest: &str) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!(
            "{}\n(cut at {most} of {} characters: {rest})",
            &text[..at],
            text.chars().count()
        ),
        None => text.to_owned(),
    }
}

/// Places in the code as an agent reads them, grouped under their file so a path is said
/// once: `  line  text` each, `*` after the line when this change touches it. A declaration
/// stands alone as `path:line` with its first lines under it.
fn places(found: &Value) -> String {
    let all = found.as_array().map_or(&[][..], Vec::as_slice);
    let shape = SHAPE.try_with(Clone::clone).unwrap_or_default();
    let (mut out, mut file) = (String::new(), "");
    if shape.detail == Detail::Brief {
        let mut files: Vec<(&str, usize)> = Vec::new();
        for place in all {
            let path = place["path"].as_str().unwrap_or("?");
            match files.iter_mut().find(|(p, _)| *p == path) {
                Some((_, n)) => *n += 1,
                None => files.push((path, 1)),
            }
        }
        for (path, n) in files {
            let _ = writeln!(out, "{path} ({n} line{})", if n == 1 { "" } else { "s" });
        }
        return out;
    }
    let most = shape.limit.unwrap_or(if shape.detail == Detail::Full {
        400
    } else {
        MOST_PLACES
    });
    for place in all.iter().skip(shape.offset).take(most) {
        let changed = if place["changed"] == true { "*" } else { "" };
        let path = place["path"].as_str().unwrap_or("?");
        if let Some(snippet) = place["snippet"].as_str() {
            let _ = writeln!(out, "{path}:{}{changed}", place["line"]);
            for line in snippet.lines() {
                let _ = writeln!(out, "  {line}");
            }
            file = "";
            continue;
        }
        // path:line on every place: the next call's `at`.
        let _ = &file;
        file = path;
        let text = place["text"].as_str().unwrap_or("");
        let _ = writeln!(out, "{path}:{}{changed}  {text}", place["line"]);
    }
    let shown = shape.offset + most;
    if all.len() > shown {
        let _ = writeln!(
            out,
            "(+{} more: offset={shown} for the rest)",
            all.len() - shown
        );
    }
    out
}

/// An identifier's uses: the lines this change touches first.
fn uses(found: &Value, name: &str) -> String {
    let mut out = String::new();
    for (title, key) in [
        ("Touched by this change", "changed"),
        ("Elsewhere", "untouched"),
        ("Same text, not checked to be the same thing", "text"),
    ] {
        let list = places(&found[key]);
        if !list.is_empty() {
            let _ = write!(out, "{title}:\n{list}");
        }
    }
    if found["truncated"] == true {
        out.push_str("(more than nit lists; narrow it with scope)\n");
    }
    if out.is_empty() {
        format!("No use of {name} found.")
    } else {
        out
    }
}

/// A name's uses narrowed to the ones that can be a call of `name` declared on `line` of `path`:
/// those in files of a language that shares names with it, not the declaration, calls (`name(`)
/// first. How many other languages' it left out.
fn calls_first(found: &mut Value, path: &str, line: Option<u64>, name: &str) -> usize {
    let lang = nit_core::Lang::from_path(path);
    let mut left_out = 0;
    for key in ["changed", "untouched", "text"] {
        let Some(list) = found[key].as_array_mut() else {
            continue;
        };
        list.retain(|place| !(place["path"] == path && place["line"].as_u64() == line));
        let before = list.len();
        list.retain(|place| {
            let theirs = place["path"].as_str().and_then(nit_core::Lang::from_path);
            match (lang, theirs) {
                (Some(ours), Some(theirs)) => ours.shares_names_with(theirs),
                _ => true,
            }
        });
        left_out += before - list.len();
        list.sort_by_key(|place| {
            let line = place["text"]
                .as_str()
                .or_else(|| place["snippet"].as_str())
                .unwrap_or("");
            !is_call(line, name)
        });
    }
    left_out
}

/// `callers` without a language server: the name's uses by nit's reading in files of the
/// declaration's language, calls first.
fn callers_by_name(why: &str, mut found: Value, at: (&str, Option<u64>), name: &str) -> String {
    let left_out = calls_first(&mut found, at.0, at.1, name);
    let mut by_name = uses(&found, name);
    if left_out > 0 {
        let _ = writeln!(
            by_name,
            "({left_out} uses in files of another language left out)"
        );
    }
    format!("Callers by nit's reading ({why}): {name}'s uses, the calls among them.\n{by_name}")
}

/// Whether a name's uses hold a call of it in code outside `path`.
fn called_elsewhere(uses: &Value, path: &str, name: &str) -> bool {
    ["changed", "untouched"]
        .iter()
        .filter_map(|key| uses[key].as_array())
        .flatten()
        .any(|place| {
            place["path"].as_str().is_some_and(|p| p != path)
                && place["text"].as_str().is_some_and(|t| is_call(t, name))
        })
}

/// Whether `line` calls `name`: the name, whole, then `(`.
fn is_call(line: &str, name: &str) -> bool {
    line.match_indices(name).any(|(at, _)| {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let before = line[..at].chars().next_back().is_none_or(|c| !word(c));
        before && line[at + name.len()..].trim_start().starts_with('(')
    })
}

/// The dated files the change adds that sort before the base's newest in their folder, said
/// first: a migration dated before main's newest runs out of order, or never.
async fn backdated(engine: &(impl Engine + ?Sized)) -> String {
    use nit_code::patch::{parse, Kind};
    let added: Vec<String> = parse(&engine.patch().await)
        .into_iter()
        .filter(|f| f.kind == Kind::New)
        .map(|f| f.name)
        .collect();
    let (_, base) = engine.scope();
    let mut out = String::new();
    for (path, newest) in nit_repo::git::backdated(engine.root(), &base, &added).await {
        let newest = newest.rsplit('/').next().unwrap_or(&newest);
        let _ = writeln!(
            out,
            "Dated before {base}'s newest: {path} sorts before {newest}, so what runs the folder in name order (migrations) runs it out of order, or never where {newest} already ran. Give it a later date.\n"
        );
    }
    out
}

/// The name nit mcp asks for the first turn's findings by: not a listed tool.
pub const FIRST_TURN: &str = "nit_first_turn";

/// The heading the whole change goes under in the first turn, last.
pub const WHOLE_CHANGE: &str = "\n== The change\n";

/// The most changed lines of a restated SQL function's difference shown in the first turn.
const MOST_RESTATED_INLINE: usize = 40;
/// A change this small is shown whole in the first turn.
const MOST_WHOLE_CHANGE: usize = 6_000;

/// What nit itself found in the change, for the agent to check and report: migrations out of
/// order, restated SQL functions with their difference, specs that declare a value it alters,
/// failed CI. Then what it can break, and the change itself when it is small (last, under
/// [`WHOLE_CHANGE`]). Empty parts are left out.
pub async fn brief(engine: &Arc<dyn Engine>) -> String {
    let patch = engine.patch().await;
    let files = nit_code::patch::parse(&patch);
    let (_, base) = engine.scope();
    let mut items: Vec<String> = Vec::new();
    let added: Vec<String> = files
        .iter()
        .filter(|f| f.kind == nit_code::patch::Kind::New)
        .map(|f| f.name.clone())
        .collect();
    for (path, newest) in nit_repo::git::backdated(engine.root(), &base, &added).await {
        let newest = newest.rsplit('/').next().unwrap_or(&newest).to_owned();
        items.push(format!(
            "Migration out of order: {path} is dated before {base}'s newest, {newest}. A database that already ran the newer one runs this one out of order, or never. Fix: a later date."
        ));
    }
    for f in files.iter().filter(|f| has_extension(&f.name, "sql")) {
        let query = HashMap::from([("path".to_owned(), f.name.clone())]);
        let Ok(restated) = Arc::clone(engine).intel("restated", query).await else {
            continue;
        };
        items.extend(restated_items(&f.name, &restated));
    }
    let changed = crate::guidelines::changed_paths(&patch);
    let (impact, github, local, guidelines, every) = tokio::join!(
        Arc::clone(engine).intel("impact", HashMap::new()),
        engine.github(),
        engine.introduced(),
        crate::guidelines::load_guidelines(engine.root(), &base, &changed),
        crate::guidelines::every_guideline(engine.root(), &base)
    );
    let files = crate::guidelines::rules_for_files(&guidelines);
    if !files.is_empty() {
        items.push(format!(
            "Rules for these files, as {base} has them (read {{\"at\": \"path\"}}): check the change against them.\n   {}",
            files.join("\n   ")
        ));
    }
    let named = crate::guidelines::rules_naming(&every, &patch);
    if !named.is_empty() {
        items.push(format!(
            "Rules that name what this change adds: check each added line against its rule.\n   {}",
            named.join("\n   ")
        ));
    }
    let impact = impact.unwrap_or_default();
    items.extend(contract_items(&impact));
    for c in github["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["state"] == "failure")
    {
        items.push(format!(
            "CI failed: {}{}. checks has the lines it flags.",
            c["name"].as_str().unwrap_or("?"),
            c["summary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map_or_default(|s| format!(" ({s})"))
        ));
    }
    let mut out = String::new();
    if !items.is_empty() {
        out.push_str("== Check and report these (nit found them; each is a claim to verify)\n");
        for (i, item) in items.iter().enumerate() {
            let _ = writeln!(out, "{}. {item}", i + 1);
        }
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "== What it can break (impact)\n{}",
        radius(&impact).trim_end()
    );
    // CI only where there is some: a pull request's checks, or errors the change introduces.
    let errors = local["errors"].as_array().is_some_and(|e| !e.is_empty());
    if github["status"] == "ready" {
        let _ = writeln!(
            out,
            "\n== CI (checks)\n{}",
            (checks(&github) + &introduced(&github, &local)).trim_end()
        );
    } else if errors {
        let _ = writeln!(out, "{}", introduced(&github, &local).trim_end());
    }
    let mut out = capped(
        &out,
        MOST,
        "impact {} has what it can break whole, narrowed with scope or kinds; diff {} has the change",
    );
    if patch.len() <= MOST_WHOLE_CHANGE && !patch.trim().is_empty() {
        let _ = write!(out, "{WHOLE_CHANGE}{patch}");
    }
    out
}

/// A migration's restated SQL functions as first-turn items: the difference inline when short.
fn restated_items(path: &str, restated: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for r in restated.as_array().into_iter().flatten() {
        let (name, line) = (r["name"].as_str().unwrap_or("?"), &r["line"]);
        let Some(earlier) = r["earlier"].as_object() else {
            continue;
        };
        let diff = r["diff"].as_str().unwrap_or_default();
        if diff.is_empty() {
            continue;
        }
        let at = format!(
            "{}:{}",
            earlier["path"].as_str().unwrap_or("?"),
            earlier["line"]
        );
        let changed = diff
            .lines()
            .filter(|l| {
                (l.starts_with('+') || l.starts_with('-'))
                    && !l.starts_with("+++")
                    && !l.starts_with("---")
            })
            .count();
        let (kind, relation) = if r["overridden"] == true {
            ("Overridden SQL", "is overridden by")
        } else {
            ("Restated SQL", "restates")
        };
        if r["overridden"] == true {
            // Said first: where the later one ran, this definition never takes effect.
            out.push(format!(
                "{kind}: {name} ({path}:{line}) {relation} {at}, dated after this file, so this definition does not take effect where that one ran. diff {{\"at\": \"{path}\"}} has their {changed} differing lines: check what this one drops."
            ));
        } else if changed <= MOST_RESTATED_INLINE && r["cut"].as_u64().unwrap_or(0) == 0 {
            out.push(format!(
                "Restated SQL: {name} ({path}:{line}) restates {at}; the rest is a copy. Its only difference (old line numbers -, new +):\n{}\n   Review this hunk, and say in the review what it changes.",
                diff.trim_end()
            ));
        } else {
            out.push(format!(
                "Restated SQL: {name} ({path}:{line}) restates {at} with {changed} changed lines: diff {{\"at\": \"{path}\"}} has them."
            ));
        }
    }
    out
}

/// The spec lines among impact's readers: where a status, content type or message the change
/// alters is declared (an `OpenAPI` or JSON spec, or a status written as a key in code).
fn contract_items(impact: &Value) -> Vec<String> {
    static DECLARES: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"^\s*["']?[1-5]\d\d["']?\s*:"#).ok());
    let mut out = Vec::new();
    for symbol in impact["symbols"].as_array().into_iter().flatten() {
        for r in symbol["readers"].as_array().into_iter().flatten() {
            // A status or a content type is a contract; a message or a class is only read.
            let what = r["what"].as_str().unwrap_or_default();
            if !(what.starts_with("status ") || (!what.starts_with('"') && what.contains('/'))) {
                continue;
            }
            for p in r["places"].as_array().into_iter().flatten() {
                let path = p["path"].as_str().unwrap_or_default();
                let text = p["text"].as_str().unwrap_or_default();
                let spec = [".yaml", ".yml", ".json"].iter().any(|e| path.ends_with(e))
                    || DECLARES.as_ref().is_some_and(|d| d.is_match(text));
                if spec {
                    out.push(format!(
                        "Contract: {path}:{} declares {} that {} changes: `{}`. Read it and check it still says what the change does.",
                        p["line"],
                        r["what"].as_str().unwrap_or("?"),
                        symbol["name"].as_str().unwrap_or("?"),
                        text.trim()
                    ));
                }
            }
        }
    }
    out.truncate(MOST_CONTRACT_ITEMS);
    out
}

/// The most spec lines the first turn names.
const MOST_CONTRACT_ITEMS: usize = 5;

/// The declarations whose uses a blast radius lists; the rest are a `references` call away.
const RADIUS_DETAIL: usize = 5;

/// A change's blast radius: a table of the declarations (CSV, most used first), then the uses
/// of the first few.
/// The refactors the change left unfinished: a call it replaced in several places that code it
/// didn't touch still makes.
fn old_forms(impact: &Value) -> String {
    let mut out = String::new();
    for f in impact["oldForms"].as_array().into_iter().flatten() {
        let (old, new) = (
            f["old"].as_str().unwrap_or("?"),
            f["new"].as_str().unwrap_or("?"),
        );
        let _ = writeln!(
            out,
            "\nStill the old form: the change replaced {old}( with {new}( in {} places; {} {} it doesn't touch still call {old}(:",
            f["replaced"],
            f["left"],
            if f["left"] == 1 { "line" } else { "lines" },
        );
        out.push_str(&places(&f["places"]));
    }
    out
}

/// What changed that nothing else uses: still changed, for a reviewer to read.
fn quiet(impact: &Value) -> String {
    let quiet: Vec<String> = impact["quiet"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| {
            let gone = if q["removed"] == true {
                ", removed"
            } else {
                ""
            };
            format!(
                "{} ({}:{}{gone})",
                q["name"].as_str().unwrap_or("?"),
                q["path"].as_str().unwrap_or("?"),
                q["line"]
            )
        })
        .collect();
    if quiet.is_empty() {
        String::new()
    } else {
        format!(
            "\nAlso changed, used nowhere outside the change: {}\n",
            quiet.join(", ")
        )
    }
}

fn radius(impact: &Value) -> String {
    let symbols = impact["symbols"].as_array().map_or(&[][..], Vec::as_slice);
    let quiet = quiet(impact);
    let old = old_forms(impact);
    if symbols.is_empty() {
        return format!(
            "Nothing outside this change uses a declaration it changes or removes.\n{quiet}{old}"
        );
    }
    // Removed and exact rows first, then a SQL function's by its name's text, then rows only
    // matched by name; a row twice (two declarations of one name with the same uses) once.
    let rank = |s: &Value| match (
        s["removed"] == true,
        s["ambiguous"] == true,
        s["byString"] == true,
    ) {
        (true, ..) => 0,
        (_, false, false) => 1,
        (_, false, true) => 2,
        (_, true, _) => 3,
    };
    let mut seen = std::collections::HashSet::new();
    let mut symbols: Vec<&Value> = symbols
        .iter()
        .filter(|s| {
            seen.insert((
                s["name"].to_string(),
                s["uses"].to_string(),
                s["ambiguous"] == true,
            ))
        })
        .collect();
    symbols.sort_by_key(|s| rank(s));
    let mut out = String::from("name,at,uses,files,change,note\n");
    for symbol in &symbols {
        let text = |key: &str| symbol[key].as_str().unwrap_or("?");
        let change = changes(symbol).join(" ");
        let note = [
            ("removed", symbol["removed"] == true),
            ("by-name", symbol["ambiguous"] == true),
            ("by-string", symbol["byString"] == true),
            (
                "exact",
                symbol["exact"] == true && symbol["ambiguous"] != true,
            ),
        ]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(note, _)| *note)
        .collect::<Vec<_>>()
        .join(" ");
        let _ = writeln!(
            out,
            "{},{}:{},{},{},{change},{note}",
            text("name"),
            text("path"),
            symbol["line"],
            symbol["uses"],
            symbol["files"]
        );
    }
    if impact["truncated"] == true {
        out.push_str("(the change touches more declarations than nit asked about)\n");
    }
    let detail = SHAPE.try_with(|s| s.detail).unwrap_or_default();
    let shown = match detail {
        Detail::Brief => 0,
        Detail::Normal => RADIUS_DETAIL,
        Detail::Full => symbols.len(),
    };
    for symbol in symbols.iter().take(shown) {
        out.push_str(&reach(symbol));
    }
    if symbols.len() > shown {
        out.push_str("\n(the others' uses: symbol, or impact with detail detailed)\n");
    }
    out.push_str(&quiet);
    out.push_str(&old);
    out.push_str("\nNext: read a call site with read (path:line); symbol with show callers for exact callers; diff for what changed in a file.\n");
    out
}

/// Past this many uses, a row matched only by name lists none: they'd read as callers.
const MOST_BY_NAME: u64 = 50;
/// Past this many lines, a changed string's readers are one line: it's a common word.
const MOST_TEXT_READERS: u64 = 20;

/// A blast radius row's kinds of change: `signature`, `throws`, `returns`, `literal`, `body`.
fn changes(symbol: &Value) -> Vec<&str> {
    symbol["change"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// What one changed declaration can break, by the kind of change: its uses for a signature or
/// return, what reads its changed thrown value or string, a line for a change inside its body.
fn reach(symbol: &Value) -> String {
    let name = symbol["name"].as_str().unwrap_or("?");
    let change = changes(symbol);
    let mut out = String::new();
    let uses = symbol["uses"].as_u64().unwrap_or(0);
    if symbol["ambiguous"] == true && uses > MOST_BY_NAME {
        // Many uses of a name others share: listing some would read as callers.
        let _ = writeln!(
            out,
            "\n{name}: {uses} uses by name, not resolved; symbol {{\"name\": \"{name}\", \"at\": \"{}:{}\", \"show\": [\"callers\"]}}",
            symbol["path"].as_str().unwrap_or("?"),
            symbol["line"]
        );
    } else if symbol["places"].as_array().is_some_and(|p| !p.is_empty()) {
        let _ = writeln!(out, "\n{name}:");
        out.push_str(&places(&symbol["places"]));
    }
    let readers = symbol["readers"].as_array().map_or(&[][..], Vec::as_slice);
    if !readers.is_empty() {
        let _ = writeln!(
            out,
            "\n{name} changed what it throws, returns or writes ({}): what reads it, not its {} uses, is what can break:",
            change.join(", "),
            symbol["uses"]
        );
        for r in readers {
            let what = r["what"].as_str().unwrap_or("?");
            let lines = r["uses"].as_u64().unwrap_or(0);
            // A string on hundreds of lines is a common word, not this value's readers.
            if what.starts_with('"') && lines > MOST_TEXT_READERS {
                let _ = writeln!(
                    out,
                    "{what}: {lines} lines, too common to be this change's readers"
                );
                continue;
            }
            let _ = writeln!(
                out,
                "{what} ({lines} line{}):",
                if lines == 1 { "" } else { "s" }
            );
            out.push_str(&places(&r["places"]));
        }
    } else if change.iter().any(|k| matches!(*k, "throws" | "literal"))
        && !change.contains(&"signature")
    {
        let _ = writeln!(
            out,
            "\n{name} changed what it throws or writes, and no line outside the change reads its status, message, class or content type."
        );
    }
    if change == ["body"] {
        let _ = writeln!(
            out,
            "\n{name} changed only inside its body (not its signature, a thrown or returned value, or a string): its {} uses are counted, not listed. symbol with show callers lists them if what it computes changed.",
            symbol["uses"]
        );
    }
    out
}

/// Why an answer is empty, when the language server is why.
fn waiting(answer: &Value) -> Option<&'static str> {
    if answer["loading"] == true {
        Some("The language server is still loading the project. Ask again shortly, or ask symbol for the uses.")
    } else if answer["note"].is_string() {
        Some("This needs a language server, and none is on for this file. Ask symbol for the uses instead.")
    } else {
        None
    }
}

/// A migration's restated SQL functions and views, each against the definition it replaces:
/// the lines that differ, or that it is new.
fn restatements(restated: &Value) -> String {
    let mut out = String::new();
    for r in restated.as_array().into_iter().flatten() {
        let (name, line) = (r["name"].as_str().unwrap_or("?"), &r["line"]);
        let Some(earlier) = r["earlier"].as_object() else {
            let _ = writeln!(out, "{name} (line {line}) is new: no earlier definition.\n");
            continue;
        };
        let at = format!(
            "{}:{}",
            earlier["path"].as_str().unwrap_or("?"),
            earlier["line"]
        );
        if r["overridden"] == true {
            let _ = writeln!(
                out,
                "Overridden: {at} defines {name} after this file, so this definition does not take effect where that one ran; the difference below is against that one."
            );
        }
        let diff = r["diff"].as_str().unwrap_or_default();
        if diff.is_empty() {
            let _ = writeln!(out, "{name} (line {line}) restates {at} unchanged.\n");
            continue;
        }
        let unchanged = r["end"]
            .as_u64()
            .zip(line.as_u64())
            .map(|(end, first)| (end + 1).saturating_sub(first))
            .map_or_default(|length| {
                let n = length.saturating_sub(added_lines(diff) as u64);
                format!("; the other {n} lines are unchanged from {at}")
            });
        let _ = write!(
            out,
            "{name} (line {line}) against the definition it replaces, {at} (old line numbers -, new +{unchanged}):\n{diff}"
        );
        if let Some(cut) = r["cut"].as_u64().filter(|c| *c > 0) {
            let _ = writeln!(out, "…{cut} more lines of difference: read_file both.");
        }
        out.push('\n');
    }
    out
}

/// A changed file as `diff` shows it: a migration's restated functions first, then a new one's
/// lines outside them (not the copies again), or the rest by syntax.
fn file_answer(path: &str, changes: &str, diff: &Value, restated: &Value) -> String {
    let file = nit_code::patch::parse(changes).pop();
    match file.filter(|f| f.kind == nit_code::patch::Kind::New) {
        Some(file) if restated_spans(restated).next().is_some() => {
            restatements(restated) + &outside(&file, restated)
        }
        _ => restatements(restated) + &by_syntax(path, changes, diff),
    }
}

/// How many lines a unified diff adds.
fn added_lines(diff: &str) -> usize {
    diff.lines()
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        .count()
}

/// The lines of the definitions a migration restates: `(first, last)`.
fn restated_spans(restated: &Value) -> impl Iterator<Item = (u64, u64)> + '_ {
    restated
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["earlier"].is_object())
        .filter_map(|r| Some((r["line"].as_u64()?, r["end"].as_u64()?)))
}

/// A new file's lines outside the definitions it restates, numbered, blank lines left out.
fn outside(file: &nit_code::patch::FileDiff, restated: &Value) -> String {
    let spans: Vec<(u64, u64)> = restated_spans(restated).collect();
    let mut out = String::new();
    let mut last = 0;
    for (i, text) in file.addition_lines.iter().enumerate() {
        let n = i as u64 + 1;
        if text.trim().is_empty() || spans.iter().any(|(a, b)| (*a..=*b).contains(&n)) {
            continue;
        }
        if last > 0 && n != last + 1 {
            out.push('\n');
        }
        let _ = writeln!(out, "+{n}  {}", text.trim_end());
        last = n;
    }
    if out.is_empty() {
        "Nothing else in the file.\n".to_owned()
    } else {
        format!("The rest of the file, outside what it restates:\n{out}")
    }
}

/// The most changed lines `semantic_diff` shows; past them, `file_diff` has the rest.
const MOST_SHOWN: usize = 400;

/// A line with the token ranges `spans` (UTF-16 `[column, length]`, as the page takes them)
/// marked «so», when they don't cover the whole line.
fn marked(line: &str, spans: Option<&Value>) -> String {
    let ranges: Vec<(u64, u64)> = spans
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r[0].as_u64()?, r[1].as_u64()?)))
        .collect();
    let width: u64 = line.encode_utf16().count().try_into().unwrap_or(u64::MAX);
    let whole = ranges.iter().map(|(_, n)| n).sum::<u64>()
        >= width.saturating_sub(
            line.encode_utf16()
                .take_while(|c| *c == u16::from(b' ') || *c == u16::from(b'\t'))
                .count() as u64,
        );
    if ranges.is_empty() || whole {
        return line.to_owned();
    }
    let (mut out, mut at) = (String::new(), 0u64);
    for c in line.chars() {
        if ranges.iter().any(|(s, _)| *s == at) {
            out.push('«');
        }
        out.push(c);
        at += c.len_utf16() as u64;
        if ranges.iter().any(|(s, n)| s + n == at && *n > 0) {
            out.push('»');
        }
    }
    out
}

/// One file's diff and nit's token diff of it, read hunk by hunk for `semantic_diff`.
struct Syntax<'a> {
    file: nit_code::patch::FileDiff,
    diff: &'a Value,
    /// Blocks that only moved: their first and last line before, and after.
    moves: Vec<[[u64; 2]; 2]>,
    /// Changed lines written so far, for [`MOST_SHOWN`].
    shown: usize,
}

/// One hunk as `semantic_diff` says it: its real lines, the kinds of formatting it also had,
/// and its last line on the new side.
struct HunkSaid {
    body: String,
    formatting: Vec<&'static str>,
    end: u32,
}

impl Syntax<'_> {
    fn moved(&self, line: u64, side: usize) -> bool {
        self.moves
            .iter()
            .any(|m| line >= m[side][0] && line <= m[side][1])
    }

    /// Lines `from..from + n` of a side not in a moved block, with their index in the side's lines.
    fn lines(&self, side: usize, from: u32, n: u32, at: usize) -> Vec<(u64, usize)> {
        (0..n as usize)
            .map(|i| (u64::from(from) + i as u64, at + i))
            .filter(|&(line, _)| !self.moved(line, side))
            .collect()
    }

    fn hunk(&mut self, h: usize) -> HunkSaid {
        let kinds: Vec<Option<&'static str>> = self.diff["noise"][h]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| match k.as_str() {
                Some("layout") => Some("layout"),
                Some("commas") => Some("commas"),
                Some("imports") => Some("imports"),
                Some(_) => Some("formatting"),
                None => None,
            })
            .collect();
        let hunk = self.file.hunks[h].clone();
        let (mut old, mut new) = (hunk.deletion_start, hunk.addition_start);
        let mut said = HunkSaid {
            body: String::new(),
            formatting: Vec::new(),
            end: hunk.addition_start,
        };
        let mut index = 0;
        for part in &hunk.parts {
            let c = match *part {
                nit_code::patch::Part::Context(n) => {
                    (old, new) = (old + n, new + n);
                    continue;
                }
                nit_code::patch::Part::Change(c) => c,
            };
            match kinds.get(index).copied().flatten() {
                Some(kind) if !said.formatting.contains(&kind) => said.formatting.push(kind),
                Some(_) => {}
                None => {
                    let removed = self.lines(0, old, c.deletions, c.deletion_index);
                    let added = self.lines(1, new, c.additions, c.addition_index);
                    self.write(&mut said.body, '-', &removed);
                    self.write(&mut said.body, '+', &added);
                }
            }
            index += 1;
            (old, new) = (old + c.deletions, new + c.additions);
        }
        said.end = new.saturating_sub(1).max(hunk.addition_start);
        said
    }

    /// Changed lines of one side, numbered, with their changed tokens marked.
    fn write(&mut self, out: &mut String, sign: char, lines: &[(u64, usize)]) {
        let (side, text) = if sign == '-' {
            ("deletions", &self.file.deletion_lines)
        } else {
            ("additions", &self.file.addition_lines)
        };
        for &(line, i) in lines {
            self.shown += 1;
            if self.shown <= MOST_SHOWN {
                let text = text.get(i).map_or("", String::as_str);
                let spans = self.diff[side].get(line.to_string());
                let _ = writeln!(out, "{line:>5}{sign} {}", marked(text, spans));
            }
        }
    }
}

/// One file compared by syntax, spelled out: what to skip (hunks that only reformat, blocks
/// that only moved, from where to where), then the real changes with their lines, the tokens
/// that changed marked «so» and moved lines left out. `file_patch` is the file's diff, `diff`
/// nit's token diff of it.
fn by_syntax(path: &str, file_patch: &str, diff: &Value) -> String {
    let (Some(_), Some(file)) = (
        diff["noise"].as_array(),
        nit_code::patch::parse(file_patch).pop(),
    ) else {
        return format!(
            "nit can't compare {path} by syntax: it isn't changed, or nit has no grammar for it."
        );
    };
    let moves = diff["moves"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let n = |k: &str, i: usize| m[k][i].as_u64();
            Some([[n("old", 0)?, n("old", 1)?], [n("new", 0)?, n("new", 1)?]])
        })
        .collect();
    let mut syntax = Syntax {
        file,
        diff,
        moves,
        shown: 0,
    };
    let (mut skip, mut real, mut real_hunks) = (Vec::new(), String::new(), 0);
    for h in 0..syntax.file.hunks.len() {
        let HunkSaid {
            body,
            formatting,
            end,
        } = syntax.hunk(h);
        let lines = format!(
            "hunk {} (lines {}-{end})",
            h + 1,
            syntax.file.hunks[h].addition_start
        );
        if body.is_empty() && !formatting.is_empty() {
            skip.push(format!(
                "{lines}: formatting only ({})",
                formatting.join(", ")
            ));
        } else if !body.is_empty() {
            real_hunks += 1;
            let also = if formatting.is_empty() {
                String::new()
            } else {
                format!(", the rest formatting ({})", formatting.join(", "))
            };
            let _ = write!(real, "\n{lines}{also}:\n{body}");
        }
    }
    for m in &syntax.moves {
        skip.push(format!(
            "lines {}-{} only moved, unchanged, to {}-{}",
            m[0][0], m[0][1], m[1][0], m[1][1]
        ));
    }
    // Nothing to set aside: the syntax view would only restate the diff, so the diff it is.
    if skip.is_empty() {
        return file_patch.to_owned();
    }
    let mut out = format!(
        "{path} by syntax: {real_hunks} of {} hunks change code.\n",
        syntax.file.hunks.len()
    );
    if !skip.is_empty() {
        let _ = write!(
            out,
            "\nSkip, nothing real changed:\n- {}\n",
            skip.join("\n- ")
        );
    }
    if real.is_empty() {
        out.push_str("\nNo real change: every hunk only reformats or moves code.\n");
    } else {
        let _ = write!(
            out,
            "\nReal changes (old line -, new line +, changed tokens «so»):{real}"
        );
    }
    if syntax.shown > MOST_SHOWN {
        let more = syntax.shown - MOST_SHOWN;
        let _ = writeln!(
            out,
            "(+{more} more changed lines: read them, path:start-end)"
        );
    }
    out
}

/// What every op that reads the change says of a review with none: plainly, and how to point
/// the tools at one.
fn no_change(engine: &dyn Engine) -> String {
    let (branch, base) = engine.scope();
    format!(
        "This review has no changes: {branch} has nothing {base} doesn't, so there is nothing to break. If you meant a pull request or another branch, review with a target points the tools at it."
    )
}

/// How many lines of an annotation's message, after its first, a failed check shows.
const ANNOTATION_LINES: usize = 40;

/// One line of an annotation's message, trimmed and cut at 300 characters.
fn cut_line(line: &str) -> String {
    let line = line.trim();
    match line.char_indices().nth(300) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// An annotation the runner makes about itself, not about the code: a step's exit code
/// ("Process completed with exit code 1.") and its notices (a deprecated action, a runner image).
fn runner_noise(a: &Value) -> bool {
    let message = a["message"].as_str().unwrap_or("");
    a["path"] == ".github"
        && (message.starts_with("Process completed with exit code") || a["level"] == "notice")
}

/// The pull request's checks as an agent reads them: failures with the lines they flag and how
/// to read their logs, then what runs and how many passed.
/// The errors the change introduces, by the language servers: after CI, and only where CI's own
/// typecheck can't say (none ran, it's still running, or there is no pull request).
fn introduced(github: &Value, local: &Value) -> String {
    if local.is_null() {
        return String::new();
    }
    let typecheck = github["checks"].as_array().into_iter().flatten().find(|c| {
        let name = c["name"].as_str().unwrap_or_default().to_lowercase();
        ["typecheck", "type check", "tsc", "types"]
            .iter()
            .any(|t| name.contains(t))
    });
    let mut out = String::from("\n== Errors the change introduces (language servers, here)\n");
    if let Some(check) = typecheck.filter(|c| c["state"] != "pending") {
        let _ = writeln!(
            out,
            "CI's {} ran on the head commit: its result above is the change's.",
            check["name"].as_str().unwrap_or("typecheck")
        );
        return out;
    }
    let notes = local["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    if let Some(why) = local["cantTell"].as_str() {
        let _ = writeln!(out, "Not answered: {why}");
        for note in notes {
            let _ = writeln!(out, "{note}");
        }
        return out;
    }
    let errors = local["errors"].as_array().map_or(&[][..], Vec::as_slice);
    for e in errors {
        let rule = match (e["rule"].as_str(), e["name"].as_str()) {
            (Some("use"), Some(name)) => format!("at a use of {name}, which the change altered"),
            _ => "on a line the change touched".to_owned(),
        };
        let _ = writeln!(
            out,
            "{}:{}  [{rule}] {}",
            e["path"].as_str().unwrap_or("?"),
            e["line"],
            e["message"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
        );
    }
    if errors.is_empty() && local["answered"].as_u64().is_some_and(|n| n > 0) {
        out.push_str("None on the lines the change touched or at the uses of what it changed.\n");
    }
    let other = local["other"].as_u64().unwrap_or(0);
    if other > 0 {
        let (errors, are) = if other == 1 {
            ("error", "isn't")
        } else {
            ("errors", "aren't")
        };
        let _ = writeln!(
            out,
            "({other} other {errors} in these files {are} on a changed line or a use of a changed name: nit doesn't count them as the change's.)"
        );
    }
    let unanswered: Vec<&str> = local["unanswered"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !unanswered.is_empty() {
        let _ = writeln!(
            out,
            "The server said nothing in time on: {}.",
            unanswered.join(", ")
        );
    }
    for note in notes {
        let _ = writeln!(out, "{note}");
    }
    out
}

fn checks(github: &Value) -> String {
    if github["status"] != "ready" {
        return "No pull request on GitHub that nit can read for this branch (or nit isn't signed in to GitHub), so no CI.".to_owned();
    }
    let all = github["checks"].as_array().map_or(&[][..], Vec::as_slice);
    if all.is_empty() {
        return "The pull request's head commit has no checks.".to_owned();
    }
    let of = |state: &'static str| all.iter().filter(move |c| c["state"] == state);
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_owned();
    let mut out = format!(
        "{} failed, {} running, {} passed, {} other.\n",
        of("failure").count(),
        of("pending").count(),
        of("success").count(),
        of("neutral").count()
    );
    for c in of("failure") {
        let name = text(c, "name");
        let summary = text(c, "summary");
        let _ = writeln!(
            out,
            "\nFailed: {name}{}",
            if summary.is_empty() {
                String::new()
            } else {
                format!(": {summary}")
            }
        );
        for a in github["annotations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["check"] == name.as_str() && !runner_noise(a))
        {
            let title = text(a, "title");
            // The whole message: a test's assertion names what failed on the lines after its
            // first, which is what the agent came for.
            let message = text(a, "message");
            let mut lines = message.lines().filter(|l| !l.trim().is_empty());
            let _ = writeln!(
                out,
                "  {}:{} [{}] {}{}",
                text(a, "path"),
                a["start"],
                text(a, "level"),
                if title.is_empty() {
                    String::new()
                } else {
                    format!("{title}: ")
                },
                lines.next().unwrap_or("")
            );
            let rest: Vec<&str> = lines.collect();
            for line in rest.iter().take(ANNOTATION_LINES) {
                let _ = writeln!(out, "      {}", cut_line(line));
            }
            if rest.len() > ANNOTATION_LINES {
                let _ = writeln!(
                    out,
                    "      ({} more lines: read the log below)",
                    rest.len() - ANNOTATION_LINES
                );
            }
        }
        let url = text(c, "url");
        let job = url
            .rsplit_once("/job/")
            .and_then(|(_, j)| j.split(['/', '?']).next())
            .filter(|j| j.chars().all(|c| c.is_ascii_digit()) && !j.is_empty());
        match job {
            Some(job) => {
                let _ = writeln!(out, "  log: gh run view --log-failed --job {job}");
            }
            None if !url.is_empty() => {
                let _ = writeln!(out, "  details: {url}");
            }
            None => {}
        }
    }
    let running: Vec<String> = of("pending").map(|c| text(c, "name")).collect();
    if !running.is_empty() {
        let _ = writeln!(out, "\nRunning: {}", running.join(", "));
    }
    out
}

/// A dependency's source, found where the checkout has it installed, else fetched when that is
/// allowed: where it is, the lines of one of its files, or the lines that contain a query.
async fn source(root: &Path, args: &Value) -> Result<String, String> {
    use nit_code::source::{
        fetch, guess, installed, locked, parse, repository, search, top, Caches,
    };
    let spec = args["package"].as_str().ok_or("package must be a string")?;
    let (eco, name, version) = parse(spec);
    let eco = eco.unwrap_or_else(|| guess(root));
    if !nit_code::packages::valid(eco, &name) {
        return Err(format!("{name} isn't a {eco} package name."));
    }
    let caches = Caches::here(&nit_app::store::home());
    let here = installed(root, eco, &name, &caches)
        .filter(|l| version.as_ref().is_none_or(|v| *v == l.version));
    let found = if let Some(found) = here {
        found
    } else {
        if !nit_app::conf::ConfigFile::shared()
            .get()
            .config
            .ai
            .fetch_sources
        {
            return Ok(format!(
                    "{name} isn't installed for this checkout, and fetching sources is off (Settings → MCP, or ai.fetch-sources in config.toml)."
                ));
        }
        let card = nit_code::packages::lookup(eco, &name, "").await?;
        let from_registry = card["links"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["url"].as_str())
            .find_map(repository);
        let repo = from_registry
                .or_else(|| {
                    let path: Vec<&str> = name.split('/').take(3).collect();
                    (eco == "go").then(|| repository(&format!("https://{}", path.join("/"))))?
                })
                .ok_or_else(|| format!("{name} isn't installed here, and its registry names no repository nit can fetch."))?;
        let version = version
            .or_else(|| locked(root, eco, &name))
            .or_else(|| card["latest"].as_str().map(str::to_owned))
            .ok_or_else(|| format!("No version of {name} to fetch."))?;
        fetch(
            eco,
            &name,
            &version,
            &repo,
            &nit_app::store::data_dir().join("sources"),
        )
        .await?
    };
    let how = if found.fetched {
        "fetched by nit"
    } else {
        "installed"
    };
    let mut out = format!(
        "{} {} ({eco}, {how}) at {}\n",
        found.name,
        if found.version.is_empty() {
            "?"
        } else {
            &found.version
        },
        found.dir.display()
    );
    if let Some(note) = &found.note {
        let _ = writeln!(out, "{note}");
    }
    if let Some(query) = args["query"].as_str().filter(|q| !q.is_empty()) {
        let hits = search(&found.dir, query);
        if hits.is_empty() {
            let _ = writeln!(out, "No line contains {query}.");
        } else {
            out.push_str(&hits.join("\n"));
            out.push('\n');
        }
    } else if let Some(path) = args["path"].as_str() {
        out.push_str(
            &read_file(
                &found.dir,
                path,
                args["start"].as_u64(),
                args["end"].as_u64(),
                None,
            )
            .await?,
        );
    } else {
        let _ = writeln!(out, "{}", top(&found.dir).join("  "));
        out.push_str("Search it with query, read a file with path.\n");
    }
    Ok(out)
}

/// What nit knows about the code, as an agent reads it.
/// Whether `line` has `name` as a whole identifier.
fn names(line: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    line.match_indices(name).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + name.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// The line nearest `line` (1-based) of `text` that has `name`, when `line` itself doesn't.
fn nearest(text: &str, line: u64, name: &str) -> Option<u64> {
    let lines: Vec<&str> = text.lines().collect();
    let has = |n: u64| {
        usize::try_from(n.checked_sub(1)?)
            .ok()
            .and_then(|i| lines.get(i))
            .is_some_and(|l| names(l, name))
            .then_some(n)
    };
    let most = lines.len() as u64;
    (0..=most).find_map(|d| has(line.saturating_sub(d)).or_else(|| has(line + d)))
}

/// The call's `line`, moved to the nearest line that has its `name` when it doesn't (a line
/// number a little off is a dead end otherwise), with a sentence saying so; the file as it is
/// now only, which `read_file` serves.
async fn on_its_line(root: &Path, args: &Value) -> (Value, String) {
    let (Some(path), Some(name), Some(line)) = (
        args["path"].as_str(),
        args["name"].as_str(),
        args["line"].as_u64(),
    ) else {
        return (args.clone(), String::new());
    };
    if args["old"] == true {
        return (args.clone(), String::new());
    }
    let Ok(full) = nit_repo::git::safe_path(root, path) else {
        return (args.clone(), String::new());
    };
    let Ok(text) = tokio::fs::read_to_string(&full).await else {
        return (args.clone(), String::new());
    };
    match nearest(&text, line, name) {
        Some(at) if at == line => (args.clone(), String::new()),
        Some(at) => {
            let mut moved = args.clone();
            moved["line"] = json!(at);
            let note = format!("{name} isn't on line {line} of {path}; this is for line {at}, the nearest that has it.\n");
            (moved, note)
        }
        None => (
            args.clone(),
            format!("{path} has no {name}: check the name, or find it with grep.\n"),
        ),
    }
}

async fn code(engine: &Arc<dyn Engine>, name: &str, args: &Value) -> Result<String, String> {
    let (args, moved) = if matches!(name, "definition" | "callers" | "hover") {
        on_its_line(engine.root(), args).await
    } else {
        (args.clone(), String::new())
    };
    let args = &args;
    let said = answer(engine, name, args).await?;
    Ok(format!("{moved}{said}"))
}

/// A structural search's answer: how many places, in which languages, then the places.
fn shaped(pattern: &str, found: Result<Value, String>) -> Result<String, String> {
    let found = found.map_err(|why| pattern_help(pattern, &why))?;
    let results = found["results"].as_array().map_or(0, Vec::len);
    let langs: Vec<&str> = found["langs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if results == 0 {
        return Ok(format!(
            "Nothing has the shape {pattern} ({} files that could hold it read, as {}). A metavariable takes one node ($A) or any number ($$$); a literal must match exactly.",
            found["parsed"],
            if langs.is_empty() { "no language".into() } else { langs.join(", ") }
        ));
    }
    let more = if found["truncated"] == true {
        "(more match: narrow with scope)\n"
    } else {
        ""
    };
    Ok(format!(
        "{results} place{} with the shape {pattern} ({}):\n{}{more}",
        if results == 1 { "" } else { "s" },
        langs.join(", "),
        places(&found["results"])
    ))
}

/// A pattern that didn't parse, said with what a pattern is and examples a reviewer uses.
fn pattern_help(pattern: &str, why: &str) -> String {
    format!(
        "search: the pattern {pattern:?} isn't code nit can read ({why}). Write it as the code looks, whole (balanced brackets, a full statement or expression), with $A for one node and $$$ for any number. Examples: TypeScript `throw new Response($$$)`, `catch ($E) {{ $$$ }}`, `$X.status === 429`, `postReceipt($A, $B)`, `process.env.$KEY`; Python `raise $E($$$)`; Rust `$X.unwrap()`. Name the language with lang when the pattern alone doesn't say (\"lang\": \"tsx\")."
    )
}

/// [`code`]'s answer, for a call whose line is where its name is.
/// An op's answer, with a line for each language server it came without: still loading for the
/// agent, or off and why (`intelNote`).
async fn answer(engine: &Arc<dyn Engine>, name: &str, args: &Value) -> Result<String, String> {
    let notes = Mutex::new(Vec::new());
    let text = SHAPE
        .scope(Shape::of(args), answer_with(engine, name, args, &notes))
        .await?;
    let mut notes = notes.into_inner().unwrap_or_else(PoisonError::into_inner);
    notes.dedup();
    Ok(if notes.is_empty() {
        text
    } else {
        format!("{}\n{}\n", text.trim_end(), notes.join("\n"))
    })
}

async fn answer_with(
    engine: &Arc<dyn Engine>,
    name: &str,
    args: &Value,
    notes: &Mutex<Vec<String>>,
) -> Result<String, String> {
    let text = |key: &str| {
        args[key]
            .as_str()
            .ok_or_else(|| format!("{key} must be a string"))
    };
    let ask = |what: &'static str, keys: &[&str]| {
        let mut query: HashMap<String, String> = keys
            .iter()
            .filter_map(|&key| Some((key.to_owned(), args[key].as_str()?.to_owned())))
            .collect();
        if let Some(line) = args["line"].as_u64() {
            let side = if args["old"] == true {
                "deletions"
            } else {
                "additions"
            };
            query.insert("line".into(), line.to_string());
            query.insert("side".into(), side.into());
        }
        if what == "symbols" {
            // Only the file as it is now.
            query.insert("old".into(), "0".into());
        }
        let asked = Arc::clone(engine).intel(what, query);
        async move {
            let mut found = asked.await?;
            SHAPE.with(|shape| shape.narrow(&mut found));
            if let Some(note) = found["intelNote"].as_str() {
                notes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(note.to_owned());
            }
            Ok::<Value, String>(found)
        }
    };
    Ok(match name {
        "definition" => {
            let found = ask("definition", &["path", "name"]).await?;
            let exact = found["source"] == "lsp";
            match places(&found["results"]) {
                none if none.is_empty() => format!("No declaration of {} found.", text("name")?),
                list if exact => list,
                // A line after the answer says why, when a server is off or loading.
                list => format!("{list}(nit's own reading)\n"),
            }
        }
        "references" => uses(&ask("references", &["name"]).await?, text("name")?),
        "structural" => shaped(
            text("pattern")?,
            ask("structural", &["pattern", "lang", "within"]).await,
        )?,
        "callers" => {
            let found = ask("callers", &["path", "name"]).await?;
            let list = places(&found["results"]);
            // No language server to ask, or one that found none (TypeScript with no tsconfig
            // sees only the open file): the name's uses by nit's reading, the calls among them.
            let why = match waiting(&found) {
                Some(_) if found["loading"] == true => "the language server is still loading",
                Some(_) => "no language server is on for this file",
                None if list.is_empty() => "the language server sees none",
                None => return Ok(list),
            };
            let name = text("name")?;
            let uses = ask("references", &["name"]).await?;
            let at = (text("path")?, args["line"].as_u64());
            if waiting(&found).is_none() && !called_elsewhere(&uses, at.0, name) {
                format!("Nothing calls {name}.")
            } else {
                callers_by_name(why, uses, at, name)
            }
        }
        "hover" => {
            let found = ask("hover", &["path", "name"]).await?;
            match (found["markdown"].as_str(), waiting(&found)) {
                (Some(markdown), _) => markdown.to_owned(),
                (None, Some(why)) => why.to_owned(),
                (None, None) => format!("Nothing known about {}.", text("name")?),
            }
        }
        "outline" => outline(text("path")?, &ask("symbols", &["path"]).await?),
        "blast_radius" if engine.patch().await.trim().is_empty() => no_change(engine.as_ref()),
        "blast_radius" => backdated(engine.as_ref()).await + &radius(&ask("impact", &[]).await?),
        "checks" => checks_and_errors(engine.as_ref()).await,
        "source" => source(engine.root(), args).await?,
        "semantic_diff" => {
            let path = text("path")?;
            let mut diff = ask("token_diff", &["path"]).await?;
            let changes = file_diff(&engine.patch().await, path);
            // A change that only adds lines, or only removes them (a new or deleted file
            // too), has nothing to compare by token: no hunk only reformats and no block moved,
            // so every change is real.
            if diff.is_null() && !changes.trim().is_empty() {
                diff = json!({"noise": [], "moves": [], "additions": {}, "deletions": {}});
            }
            // A migration's restated functions: an empty list for any other file.
            // First: a new migration's added lines would push them past what one answer holds.
            file_answer(path, &changes, &diff, &ask("restated", &["path"]).await?)
        }
        _ => return Err(format!("no tool {name}")),
    })
}

/// A file's declarations, a line each: `first-last kind name`.
fn outline(path: &str, found: &Value) -> String {
    let Some(symbols) = found["new"].as_array() else {
        return format!(
            "nit can't read {path}: it isn't in the working tree, or nit has no grammar for it."
        );
    };
    let mut out = String::new();
    for s in symbols {
        let (kind, name) = (s["kind"].as_str(), s["name"].as_str());
        let _ = writeln!(
            out,
            "{path}:{}-{} {} {}",
            s["line"],
            s["endLine"],
            kind.unwrap_or("?"),
            name.unwrap_or("?")
        );
    }
    out
}

/// The biggest file `read_file` reads: past it, grep finds the place.
const MOST_FILE_BYTES: u64 = 4_000_000;

/// Lines `start..=end` (1-based) of the checkout's `path`, numbered. Refuses a path that leaves
/// the checkout (through a symlink too) and git's own files. A guideline file, which the pull
/// request may have rewritten, is read as `base` has it; with no base, refused. Each path is
/// judged as written and as it really is.
async fn read_file(
    root: &Path,
    path: &str,
    start: Option<u64>,
    end: Option<u64>,
    base: Option<&str>,
) -> Result<String, String> {
    let outside = || format!("{path} is not a file of this repository.");
    let full = nit_repo::git::safe_path(root, path).map_err(|_| outside())?;
    let real = nit_repo::git::real_of(&full);
    let real_root = nit_repo::git::real_of(root);
    for inside in [full.strip_prefix(root), real.strip_prefix(&real_root)] {
        let Ok(inside) = inside else { continue };
        let relative = inside.to_string_lossy();
        if is_guideline_file(&relative) {
            let Some(base) = base else {
                return Err(format!("{path} is a guideline file, not read here."));
            };
            let text = nit_repo::git::read_at_ref(root, base, &relative)
                .await
                .ok()
                .flatten()
                .ok_or_else(|| {
                    format!("{base} has no {relative}: the change adds it, so its rules aren't the project's yet.")
                })?;
            let lines = numbered(&text, start, end)
                .unwrap_or_else(|count| format!("It has {count} lines.\n"));
            return Ok(format!(
                "({relative} as {base} has it: the project's rules, not the change's copy)\n{lines}"
            ));
        }
        let first = inside.components().next();
        if first.is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(outside());
        }
    }
    let size = tokio::fs::metadata(&real)
        .await
        .ok()
        .filter(std::fs::Metadata::is_file)
        .ok_or_else(|| format!("{path} is not a file here."))?
        .len();
    if size > MOST_FILE_BYTES {
        return Err(format!(
            "{path} is {size} bytes, too big to read: grep it instead."
        ));
    }
    let bytes = tokio::fs::read(&real)
        .await
        .map_err(|e| format!("{path}: {e}"))?;
    if bytes.contains(&0) {
        return Err(format!("{path} is not text."));
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(numbered(&text, start, end).unwrap_or_else(|count| format!("{path} has {count} lines.")))
}

/// Lines `start..=end` (1-based) of `text`, numbered; or how many it has, for a range past them.
fn numbered(text: &str, start: Option<u64>, end: Option<u64>) -> Result<String, usize> {
    let count = text.lines().count();
    let line =
        |n: Option<u64>, or: usize| n.map_or(or, |n| usize::try_from(n).unwrap_or(usize::MAX));
    let (first, last) = (line(start, 1).max(1), line(end, count).min(count));
    if first > last {
        return Err(count);
    }
    let width = last.to_string().len();
    let mut out = String::new();
    for (n, text) in (1..)
        .zip(text.lines())
        .skip(first - 1)
        .take(last + 1 - first)
    {
        let _ = writeln!(out, "{n:>width$}  {text}");
    }
    Ok(out)
}

/// A quoted string as code may write it instead: the other quotes, then none.
fn requoted(query: &str) -> Vec<String> {
    let Some(start) = query.find(['"', '\'']) else {
        return Vec::new();
    };
    let quote = &query[start..=start];
    let (head, rest) = query.split_at(start);
    let Some(inner) = rest[1..].strip_suffix(quote).filter(|i| !i.is_empty()) else {
        return Vec::new();
    };
    let other = if quote == "\"" { "'" } else { "\"" };
    vec![
        format!("{head}{other}{inner}{other}"),
        format!("{head}{inner}"),
    ]
}

/// `grep`, and for a quoted string with no match as written, the same string as code may quote
/// it, saying which matched.
async fn grep(engine: &Arc<dyn Engine>, query: &str, regex: bool) -> String {
    let said = engine.grep(query, regex).await;
    if regex || !said.starts_with("No matches for ") {
        return said;
    }
    for other in requoted(query) {
        let again = engine.grep(&other, false).await;
        if !again.starts_with("No matches for ") {
            return format!("No matches for {query} as written; for {other}:\n{again}");
        }
    }
    said
}

/// What a tool says back. `Err` is a mistake in the call, shown to the agent as a tool error.
pub(crate) async fn call(
    tools: &Toolset,
    engine: &Arc<dyn Engine>,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    let text = |key: &str| {
        args[key]
            .as_str()
            .ok_or_else(|| format!("{key} must be a string"))
    };
    let said = match name {
        "read_guideline" => {
            let path = text("path")?;
            tools
                .guidelines
                .as_ref()
                .and_then(|g| guideline_text(g, path))
                .map_or_else(
                    || format!("No guideline at {path} applies to this change."),
                    |g| g.text.clone(),
                )
        }
        "file_diff" => {
            let path = text("path")?;
            let whole = match &tools.patch {
                Some(given) => Arc::clone(given),
                None => engine.patch().await,
            };
            let diff = file_diff(&whole, path);
            if whole.trim().is_empty() {
                no_change(engine.as_ref())
            } else if diff.is_empty() {
                format!("{path} has no changes in this review.")
            } else {
                diff
            }
        }
        "grep" => {
            grep(
                engine,
                text("query")?,
                args["regex"].as_bool().unwrap_or(false),
            )
            .await
        }
        "multi_grep" => {
            let patterns: Vec<String> = args["patterns"]
                .as_array()
                .map(|p| {
                    p.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .filter(|p: &Vec<String>| (1..=12).contains(&p.len()))
                .ok_or("patterns must be 1 to 12 strings")?;
            engine
                .multi_grep(&patterns, args["constraints"].as_str())
                .await
        }
        "find_files" => engine.find(text("query")?).await,
        "whole_diff" => whole_diff(tools, engine, args).await,
        "review" => return Err(
            "review is answered by nit mcp, which these tools are served through: call it there."
                .into(),
        ),
        "read_file" => {
            let (_, base) = engine.scope();
            read_file(
                engine.root(),
                text("path")?,
                args["start"].as_u64(),
                args["end"].as_u64(),
                Some(&base),
            )
            .await?
        }
        // search's pattern mode: the new tools' only, not the old code tool's.
        "structural" => code(engine, name, args).await?,
        _ if CODE.contains(&name) => code(engine, name, args).await?,
        _ => return Err(format!("no tool {name}")),
    };
    let (most, rest) = room(name);
    Ok(capped(&said, most, rest))
}

/// CI's checks and the errors the change introduces; with neither, a line saying so.
async fn checks_and_errors(engine: &(impl Engine + ?Sized)) -> String {
    let (github, local) = tokio::join!(engine.github(), engine.introduced());
    let local = introduced(&github, &local);
    let ci = checks(&github);
    if local.is_empty() && github["status"] != "ready" {
        ci + " Nothing more here."
    } else {
        ci + &local
    }
}

/// Whether `path` ends in `.ext`, whatever its letter case.
fn has_extension(path: &str, ext: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Where a changed file comes in the whole change: migrations, then what impact lists, then the
/// rest of the code, then tests, then docs and lock files.
fn importance(path: &str, impacted: &std::collections::HashSet<&str>) -> u8 {
    static TEST: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(^|[/.])(tests?|specs?|__tests__|__mocks__|fixtures?)([/.]|$)").ok()
    });
    let lower = path.to_ascii_lowercase();
    if lower.contains("migrat") || has_extension(path, "sql") {
        0
    } else if impacted.contains(path) {
        1
    } else if TEST.as_ref().is_some_and(|t| t.is_match(&lower)) {
        3
    } else if [
        ".md",
        ".mdx",
        ".txt",
        ".po",
        ".lock",
        "lock.json",
        "lock.yaml",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
        || lower.starts_with("docs/")
    {
        4
    } else {
        2
    }
}

/// The whole change, a file at a time by [`importance`], each as `diff` shows it, within one
/// answer; past it, the offset to go on from.
async fn whole_diff(tools: &Toolset, engine: &Arc<dyn Engine>, args: &Value) -> String {
    let patch = engine.patch().await;
    if patch.trim().is_empty() {
        return no_change(engine.as_ref());
    }
    let impact = Arc::clone(engine)
        .intel("impact", HashMap::new())
        .await
        .unwrap_or_default();
    let impacted: std::collections::HashSet<&str> = impact["symbols"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["path"].as_str())
        .collect();
    let mut files: Vec<String> = nit_code::patch::parse(&patch)
        .into_iter()
        .map(|f| f.name)
        .collect();
    files.sort_by_key(|p| importance(p, &impacted));
    let from = usize::try_from(args["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
    let mut out = String::new();
    let mut next = from;
    for path in files.iter().skip(from) {
        let said = Box::pin(call(tools, engine, "semantic_diff", &json!({"path": path}))).await;
        let text = match said {
            Ok(t) if t.starts_with("nit can't compare") => file_diff(&patch, path),
            Ok(t) | Err(t) => t,
        };
        let part = format!("=== {path}\n{}\n\n", text.trim_end());
        if next > from && out.len() + part.len() > MOST_DIFF {
            break;
        }
        out.push_str(&part);
        next += 1;
    }
    if next < files.len() {
        let _ = writeln!(
            out,
            "({} files left: diff {{\"offset\": {next}}})",
            files.len() - next
        );
    }
    out
}

/// How long an op's answer may be, and how to get what a cut leaves out.
fn room(name: &str) -> (usize, &'static str) {
    match name {
        "whole_diff" => (
            MOST_DIFF,
            "diff {\"offset\": N} goes on from the next file, diff {\"at\": \"path\"} shows one",
        ),
        "file_diff" | "semantic_diff" => (
            MOST_DIFF,
            "read the rest of the file with read, \"path:start-end\", from the last line shown",
        ),
        "read_file" => (MOST, "read on from the last line shown, \"path:start-end\""),
        "outline" => (
            MOST,
            "read the declarations you need by range, \"path:start-end\"",
        ),
        _ => (
            MOST,
            "narrow it with scope, or page its lists with limit and offset",
        ),
    }
}

/// What `help name=options` says: the options any op takes, and the batch form.
const OPTIONS: &str = "Options any op takes, beside its own arguments:
- scope: a path prefix or *.ext, or a list of them; ! leaves one out: \"src/\", [\"*.ts\", \"!test/\"]. Narrows every list of places (and blast_radius's rows) to those files.
- tests: false leaves test files out.
- limit, offset: how many places under each heading (40 by default), and from which; an answer that has more says the offset for the rest.
- detail: brief (files with a count of lines; blast_radius its table only), normal, or full (every place; every blast_radius row with its call sites or readers).
- kinds: for blast_radius, the kinds of change to list: signature, returns, throws, literal, body.
Several ops in one call: {\"ops\": [{\"op\": \"review\", \"target\": \"2307\"}, {\"op\": \"blast_radius\"}, {\"op\": \"checks\"}]}: each answers under its own heading (=== op args), the call's other arguments apply to each unless it sets its own, at most 8, and one that fails doesn't stop the others. A review op among them runs first.";

/// What the one `code` tool's answer ends with: which tool gives it from now on.
fn successor(op: &str) -> String {
    let tool = match op {
        "blast_radius" => "impact",
        "semantic_diff" | "file_diff" => "diff",
        "read_file" | "outline" => "read",
        "definition" | "references" | "callers" | "hover" => "symbol",
        "grep" | "multi_grep" | "find_files" => "search",
        "checks" | "source" | "review" => op,
        _ => "the tools review, impact, diff, read, symbol, search, checks, source",
    };
    format!("(The tool code goes after this release: this answer comes from {tool}.)")
}

/// The most ops one batched call runs.
const MOST_BATCHED: usize = 8;

impl Handler {
    /// One op's answer, or why it failed: a call that misses an argument is answered with how
    /// the operation is called.
    async fn one(&self, args: &Value) -> Result<String, String> {
        let op = args["op"].as_str().unwrap_or_default();
        if op == "help" {
            Ok(self.tools.help(args["name"].as_str()))
        } else if self.tools.ops().contains(&op) {
            call(&self.tools, &self.engine, op, args)
                .await
                .map_err(|why| format!("{why}\n{}", self.tools.help(Some(op))))
        } else {
            Err(format!("no op {op:?}. The ops:\n{}", self.tools.help(None)))
        }
    }

    /// Several ops run together (`ops: [{op, ...}]`), each answered under its own heading; the
    /// call's other arguments (`scope`, `detail`…) apply to each unless it sets its own. One
    /// that fails says so under its heading, and the others still answer.
    async fn batch(&self, ops: &[Value], shared: &Value) -> String {
        let calls = ops.iter().take(MOST_BATCHED).map(|item| {
            let mut args = shared.clone();
            if let (Some(args), Some(own)) = (args.as_object_mut(), item.as_object()) {
                args.remove("ops");
                args.extend(own.clone());
            }
            async move {
                let heading = heading(&args);
                match self.one(&args).await {
                    Ok(text) => format!("=== {heading}\n{}", text.trim_end()),
                    Err(why) => {
                        let op = args["op"].as_str().unwrap_or("?");
                        let first = why.lines().next().unwrap_or_default();
                        format!("=== {op} (failed)\n{first}")
                    }
                }
            }
        });
        let mut out = futures_util::future::join_all(calls).await.join("\n\n");
        if ops.len() > MOST_BATCHED {
            let _ = write!(
                out,
                "\n\n(only the first {MOST_BATCHED} ops run in one call)"
            );
        }
        out.push('\n');
        out
    }
}

/// A batched op's heading: the op and its own arguments, briefly.
fn heading(args: &Value) -> String {
    let op = args["op"].as_str().unwrap_or("?");
    let said: Vec<String> = ["target", "path", "line", "name", "query", "package"]
        .iter()
        .filter_map(|k| {
            let v = &args[*k];
            let v = v
                .as_str()
                .map(str::to_owned)
                .or_else(|| v.as_u64().map(|n| n.to_string()))?;
            Some(format!("{k}={v}"))
        })
        .collect();
    if said.is_empty() {
        op.to_owned()
    } else {
        format!("{op} {}", said.join(" "))
    }
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        // The list can change: an update brings new ops, and `nit mcp` says so when it finds a
        // new nit behind it, so a client asks for the list again instead of keeping its copy.
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .build();
        let mut info = if self.tools.is_standing() {
            capabilities.prompts = Some(PromptsCapability::default());
            ServerConfig::new(capabilities).with_instructions(INSTRUCTIONS)
        } else {
            ServerConfig::new(capabilities)
        };
        info.server_info = Implementation::new("nit", self.version);
        info
    }

    /// The skills, for the standing tools only: a run's own agent has its instructions.
    #[allow(
        clippy::unused_async_trait_impl,
        reason = "rmcp's trait declares it async"
    )]
    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        let prompts = if self.tools.is_standing() {
            SKILLS
                .iter()
                .map(|(name, skill)| Prompt::new(*name, Some(skill_parts(skill).0), None))
                .collect()
        } else {
            Vec::new()
        };
        Ok(ListPromptsResult::with_all_items(prompts))
    }

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "rmcp's trait declares it async"
    )]
    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let skill = SKILLS
            .iter()
            .find(|(name, _)| *name == request.name)
            .filter(|_| self.tools.is_standing());
        let Some((name, skill)) = skill else {
            return Err(ErrorData::invalid_params(
                format!("no prompt {}", request.name),
                None,
            ));
        };
        let (description, body) = skill_prompt(name, skill);
        let result = GetPromptResult::new(vec![PromptMessage::new_text(Role::User, body)])
            .with_description(description);
        Ok(result.into())
    }

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "rmcp's trait declares it async"
    )]
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = self.tools.tools();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        if request.name != TOOL {
            let name = request.name.as_ref();
            let offered = self.tools.surface().iter().any(|d| d.name == name);
            let said = if let Some(why) = &self.locked {
                Err(why.clone())
            } else if self.tools.is_standing() && name == FIRST_TURN {
                // nit mcp's first turn: not a tool an agent lists or calls.
                Ok(brief(&self.engine).await)
            } else if name == "review" {
                Err(
                    "review is answered by nit mcp, which serves these tools: call it there."
                        .into(),
                )
            } else if offered {
                crate::surface::answer(&self.tools, &self.engine, name, &args).await
            } else {
                let names: Vec<&str> = self.tools.surface().iter().map(|d| d.name).collect();
                Err(format!(
                    "There is no tool {name:?} here. The tools: {}.",
                    names.join(", ")
                ))
            };
            let result = match said {
                Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
                Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
            };
            return Ok(result.into());
        }
        let said = if let Some(why) = &self.locked {
            Err(why.clone())
        } else if let Some(ops) = args["ops"].as_array() {
            Ok(self.batch(ops, &args).await)
        } else {
            // nit mcp's own agents are told where the answer comes from next release.
            self.one(&args).await.map(|text| {
                if self.tools.is_standing() {
                    let op = args["op"].as_str().unwrap_or_default();
                    let gap = if text.ends_with('\n') { "" } else { "\n" };
                    format!("{text}{gap}{}", successor(op))
                } else {
                    text
                }
            })
        };
        let result = match said {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
        };
        Ok(result.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Canned;

    #[async_trait]
    impl Engine for Canned {
        async fn intel(
            self: Arc<Self>,
            what: &str,
            query: HashMap<String, String>,
        ) -> Result<Value, String> {
            let mut asked: Vec<_> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
            asked.sort();
            let place = json!([{"path": "src/a.rs", "line": 7, "changed": what == "references", "text": asked.join(" ")}]);
            Ok(match what {
                "references" => json!({"changed": place, "untouched": [], "text": []}),
                "callers" => json!({"results": [], "note": "needs a language server",
                    "intelNote": "TypeScript server is loading this project for the agent, so this is nit's own reading."}),
                "symbols" => {
                    json!({"new": [{"name": "run", "kind": "function", "line": 3, "endLine": 9}]})
                }
                "token_diff" => {
                    json!({"noise": [[null, "layout"], ["layout"]], "moves": [{"old": [1, 4], "new": [20, 23]}],
                        "additions": {"10": [[15, 1], [17, 3]]}, "deletions": {}})
                }
                "impact" => {
                    json!({"symbols": [{"name": "run", "kind": "function", "path": "src/a.rs", "line": 3, "removed": true, "uses": 1, "files": 1, "places": place}],
                        "quiet": [{"name": "helper", "path": "src/b.rs", "line": 9, "removed": false}]})
                }
                _ => json!({"results": place, "source": "lsp"}),
            })
        }
        async fn patch(&self) -> Arc<String> {
            Arc::new(
                ["diff --git a/now.rs b/now.rs\n--- a/now.rs\n+++ b/now.rs\n@@ -1 +1 @@\n-a\n+b\n",
                "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,3 @@\n-    pay(amount)\n+    pay(amount * 100)\n x\n-f(a,b)\n+f(a, b)\n@@ -30 +30,2 @@\n-g(1)\n+g(\n+1)\n"]
                    .concat(),
            )
        }
        async fn grep(&self, query: &str, regex: bool) -> String {
            format!("grep {query} {regex}")
        }
        async fn github(&self) -> Value {
            json!({"status": "ready",
                "checks": [
                    {"name": "Lint", "state": "failure", "url": "https://github.com/o/r/actions/runs/9/job/123", "summary": "2 errors"},
                    {"name": "Build", "state": "pending", "url": null, "summary": null},
                    {"name": "Types", "state": "success", "url": null, "summary": null},
                ],
                "annotations": [{"id": "Lint:0", "check": "Lint", "path": "src/a.ts", "start": 526, "end": 526,
                    "level": "failure", "title": "no-raw-rounding", "message": "Use round from @shop/utils\nmore"}]})
        }
        fn scope(&self) -> (String, String) {
            ("feature".into(), "main".into())
        }
        async fn multi_grep(&self, patterns: &[String], constraints: Option<&str>) -> String {
            format!("multi {} {constraints:?}", patterns.join("|"))
        }
        async fn find(&self, query: &str) -> String {
            format!("find {query}")
        }
        fn root(&self) -> &Path {
            Path::new("/nonexistent")
        }
    }

    #[tokio::test]
    async fn read_file_reads_the_checkouts_lines_and_nothing_outside_it_or_a_guideline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join(".claude/rules")).unwrap();
        std::fs::write(root.join("a.rs"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("AGENTS.md"), "rule").unwrap();
        std::fs::write(root.join(".claude/rules/x.md"), "rule").unwrap();
        std::fs::write(dir.path().join("x"), "secret").unwrap();
        std::os::unix::fs::symlink(dir.path().join("x"), root.join("out")).unwrap();
        std::os::unix::fs::symlink(root.join("AGENTS.md"), root.join("notes.md")).unwrap();

        let read = |path: &'static str, start, end| read_file(&root, path, start, end, None);
        assert_eq!(
            read("a.rs", Some(2), Some(3)).await.unwrap(),
            "2  two\n3  three\n"
        );
        assert_eq!(
            read("a.rs", None, None).await.unwrap(),
            "1  one\n2  two\n3  three\n"
        );
        for refused in [
            "../x",
            "out",
            "AGENTS.md",
            "src/../AGENTS.md",
            "notes.md",
            ".claude/rules/x.md",
        ] {
            let why = read(refused, None, None).await.unwrap_err();
            assert!(!why.contains("secret"), "{refused}: {why}");
        }
        assert!(is_guideline_file("docs/agents.md") && !is_guideline_file("src/a.rs"));
    }

    /// nit's `/mcp/{token}` route on a real port, with canned search.
    async fn serving(runs: Runs) -> String {
        serving_locked(runs, None).await
    }

    async fn serving_locked(runs: Runs, locked: Option<&'static str>) -> String {
        let app = axum::Router::new().route(
            "/mcp/{token}",
            axum::routing::any(
                move |axum::extract::Path(token): axum::extract::Path<String>,
                      req: Request<Body>| {
                    let runs = runs.clone();
                    let locked = locked.map(str::to_owned);
                    async move { serve(&runs, &token, Arc::new(Canned), "0.0.0", locked, req).await }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(listener, app).await });
        base
    }

    async fn rpc(url: &str, token: &str, body: Value) -> (u16, Value) {
        let response = reqwest::Client::new()
            .post(url)
            .header("authorization", format!("Bearer {token}"))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    fn tools(guidelines: Option<Guidelines>) -> Toolset {
        Toolset {
            patch: Some(Arc::new(String::new())),
            guidelines,
        }
    }

    /// Each tool answers by its name: the same list call after call, a wrong input said with
    /// the form it takes, and review left to nit mcp.
    #[tokio::test]
    async fn a_runs_tools_answer_by_name_and_say_how_to_call_them() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(tools(Some(Guidelines::default())));
        let url = format!("{base}/mcp/{}", run.token);
        let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        let (_, listed) = rpc(&url, &run.token, list).await;
        // The list is byte for byte the same, call after call: a client caches it.
        let (_, again) = rpc(
            &url,
            &run.token,
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        )
        .await;
        assert_eq!(again["result"], listed["result"]);
        assert_eq!(
            used(
                &url,
                &run.token,
                "search",
                json!({"find": ["hello"], "scope": "src/"})
            )
            .await,
            ("grep src/ hello false".to_owned(), false)
        );
        let (outline, _) = used(&url, &run.token, "read", json!({"at": "src/a.rs"})).await;
        assert!(
            outline.starts_with("src/a.rs:3-9 function run"),
            "{outline}"
        );
        let (wrong, error) = used(&url, &run.token, "read", json!({"path": "src/a.rs"})).await;
        assert!(error && wrong.contains("missing field `at`"), "{wrong}");
        let (none, error) = used(&url, &run.token, "review", json!({})).await;
        assert!(error && none.contains("nit mcp"), "{none}");
    }

    #[tokio::test]
    async fn a_runs_tools_are_listed_and_callable_with_its_token() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(tools(Some(Guidelines::default())));
        let url = format!("{base}/mcp/{}", run.token);

        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}});
        let (status, hello) = rpc(&url, &run.token, init).await;
        assert_eq!(status, 200, "{hello}");
        assert_eq!(hello["result"]["serverInfo"]["name"], "nit");

        let (_, listed) = rpc(
            &url,
            &run.token,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .await;
        // A co-review's tools: one job each, the guideline among them.
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "impact",
                "diff",
                "read",
                "symbol",
                "search",
                "checks",
                "source",
                "guideline"
            ]
        );

        assert_eq!(
            said(&url, &run.token, "grep", json!({"query": "src/ hello"})).await,
            "grep src/ hello false"
        );
        // The reviewer's own skills are gone: nit's are in the instructions.
        let gone = said(&url, &run.token, "read_skill", json!({"name": "tidy"})).await;
        assert!(!gone.contains("tidy"), "{gone}");
        assert!(!names.contains(&"skill"));
        // Usage comes when it is asked for, and with a call that got it wrong.
        let usage = said(&url, &run.token, "help", json!({"name": "grep"})).await;
        assert!(usage.starts_with("grep query [regex]") && usage.contains("Constraints go first"));
        let bad = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": TOOL, "arguments": {"op": "multi_grep", "patterns": []}}});
        let (_, refused) = rpc(&url, &run.token, bad).await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let why = refused["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            why.contains("1 to 12") && why.contains("multi_grep patterns [constraints]"),
            "{why}"
        );
    }

    #[tokio::test]
    async fn the_reading_guide_gets_only_file_diff() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(tools(None));
        let url = format!("{base}/mcp/{}", run.token);
        let (_, listed) = rpc(
            &url,
            &run.token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .await;
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["diff"]);
        let (no, error) = used(&url, &run.token, "search", json!({"find": ["x"]})).await;
        assert!(error && no.contains("The tools: diff."), "{no}");
        let grep = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": TOOL, "arguments": {"op": "grep", "query": "x"}}});
        let (_, refused) = rpc(&url, &run.token, grep).await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
    }

    #[tokio::test]
    async fn a_wrong_token_or_a_closed_run_gets_nothing() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(tools(None));
        let url = format!("{base}/mcp/{}", run.token);
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        assert_eq!(rpc(&url, "not-the-token", list.clone()).await.0, 404);
        let token = run.token.clone();
        drop(run);
        assert_eq!(rpc(&url, &token, list).await.0, 404);
    }

    /// What the operation `op` says.
    /// One of the tools' answer, and whether it is an error.
    async fn used(url: &str, token: &str, tool: &str, arguments: Value) -> (String, bool) {
        let call = json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
        let (_, called) = rpc(url, token, call).await;
        let text = called["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{called}"));
        (text.to_owned(), called["result"]["isError"] == true)
    }

    async fn said(url: &str, token: &str, op: &str, mut arguments: Value) -> String {
        arguments["op"] = json!(op);
        let call = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": TOOL, "arguments": arguments}});
        let (_, called) = rpc(url, token, call).await;
        let text = called["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{called}"));
        // The old tool's answer, without the line saying which tool gives it next release.
        text.split("(The tool code goes after this release")
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// A review's first turn in one round trip: several ops in one call, each answered under
    /// its own heading, shared options applied to each, and one op's failure not the others'.
    #[tokio::test]
    async fn several_ops_go_in_one_call() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(Toolset::standing());
        let (url, token) = (format!("{base}/mcp/{}", run.token), run.token.as_str());
        let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": TOOL, "arguments": {
            "ops": [{"op": "outline", "path": "src/a.rs"}, {"op": "grep", "query": "hello"}, {"op": "read_file"}, {"op": "nope"}],
            "detail": "brief",
        }}});
        let (_, called) = rpc(&url, token, call).await;
        let text = called["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(called["result"]["isError"], json!(false), "{called}");
        assert!(
            text.starts_with("=== outline path=src/a.rs\nsrc/a.rs:3-9 function run\n"),
            "{text}"
        );
        assert!(
            text.contains("\n=== grep query=hello\ngrep hello false\n"),
            "{text}"
        );
        assert!(
            text.contains("\n=== read_file (failed)\npath must be a string"),
            "{text}"
        );
        assert!(
            text.contains("\n=== nope (failed)\nno op \"nope\""),
            "{text}"
        );
        // The tool takes the batch and the shaping options.
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let (_, listed) = rpc(&url, token, list).await;
        let code = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == TOOL)
            .unwrap();
        let props = &code["inputSchema"]["properties"];
        for key in [
            "ops", "scope", "tests", "limit", "offset", "detail", "kinds",
        ] {
            assert!(props.get(key).is_some(), "{key} missing from {props}");
        }
        // It only reads: clients that read the hints (Claude Code, Codex) may run it unasked and
        // in parallel. It reaches GitHub and package registries, so not a closed world.
        assert_eq!(
            listed["result"]["tools"][0]["annotations"],
            json!({"readOnlyHint": true, "openWorldHint": true})
        );
    }

    #[tokio::test]
    async fn locked_tools_are_listed_and_every_call_says_why() {
        let runs = Runs::default();
        let base = serving_locked(runs.clone(), Some("part of nit Pro")).await;
        let run = runs.open(Toolset::standing());
        let (url, token) = (format!("{base}/mcp/{}", run.token), run.token.as_str());

        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let (_, listed) = rpc(&url, token, list).await;
        assert_eq!(listed["result"]["tools"][0]["name"], "review");

        for (op, arguments) in [("help", json!({})), ("grep", json!({"query": "run"}))] {
            let mut arguments = arguments;
            arguments["op"] = json!(op);
            let call = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": TOOL, "arguments": arguments}});
            let (_, called) = rpc(&url, token, call).await;
            assert_eq!(called["result"]["isError"], true, "{called}");
            assert_eq!(called["result"]["content"][0]["text"], "part of nit Pro");
        }
    }

    #[tokio::test]
    async fn the_standing_tools_read_the_code_and_the_patch_as_it_is_now() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let run = runs.open(Toolset::standing());
        let (url, token) = (format!("{base}/mcp/{}", run.token), run.token.as_str());

        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let (_, listed) = rpc(&url, token, list).await;
        let tools = listed["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "review", "impact", "diff", "read", "symbol", "search", "checks", "source",
                "comment", "comments", "reply", TOOL
            ]
        );
        let code = tools.iter().find(|t| t["name"] == TOOL).unwrap();
        let ops = &code["inputSchema"]["properties"]["op"]["enum"];
        assert_eq!(ops.as_array().map(Vec::len), Some(CODE.len() + 3), "{ops}");
        assert!(ops.to_string().contains("\"review\""));
        assert!(!ops.to_string().contains("read_guideline"));

        let at = json!({"path": "src/a.rs", "line": 7, "name": "run", "old": true});
        assert_eq!(
            said(&url, token, "definition", at).await,
            "src/a.rs:7  line=7 name=run path=src/a.rs side=deletions\n"
        );
        assert_eq!(
            said(&url, token, "references", json!({"name": "run"})).await,
            "Touched by this change:\nsrc/a.rs:7*  name=run\n"
        );
        let at = json!({"path": "src/a.rs", "line": 3, "name": "run"});
        let callers = said(&url, token, "callers", at).await;
        assert!(
            callers.starts_with(
                "Callers by nit's reading (no language server is on for this file): run's uses"
            ) && callers.contains("src/a.rs:7*"),
            "{callers}"
        );
        // Said once, after the answer: the reading it came from, and why.
        assert!(
            callers.ends_with("\nTypeScript server is loading this project for the agent, so this is nit's own reading.\n"),
            "{callers}"
        );
        assert_eq!(
            said(&url, token, "outline", json!({"path": "src/a.rs"})).await,
            "src/a.rs:3-9 function run\n"
        );
        assert_eq!(
            said(&url, token, "semantic_diff", json!({"path": "src/a.rs"})).await,
            "src/a.rs by syntax: 1 of 2 hunks change code.\n\nSkip, nothing real changed:\n- hunk 2 (lines 30-31): formatting only (layout)\n- lines 1-4 only moved, unchanged, to 20-23\n\nReal changes (old line -, new line +, changed tokens «so»):\nhunk 1 (lines 10-12), the rest formatting (layout):\n   10-     pay(amount)\n   10+     pay(amount «*» «100»)\n"
        );
        assert!(said(&url, token, "file_diff", json!({"path": "now.rs"}))
            .await
            .contains("+b"));
        assert_eq!(
            said(&url, token, "blast_radius", json!({})).await,
            "name,at,uses,files,change,note\nrun,src/a.rs:3,1,1,,removed\n\nrun:\nsrc/a.rs:7  \n\nAlso changed, used nowhere outside the change: helper (src/b.rs:9)\n\nNext: read a call site with read (path:line); symbol with show callers for exact callers; diff for what changed in a file.\n"
        );
    }

    /// A new migration that restates a 1,600-line function shows the lines that differ from the
    /// definition it replaces and the lines outside it, not the copy again.
    #[test]
    fn a_new_migration_shows_only_what_it_doesnt_restate() {
        let patch = "diff --git a/m.sql b/m.sql\nnew file mode 100644\n--- /dev/null\n+++ b/m.sql\n@@ -0,0 +1,6 @@\n+-- why\n+CREATE OR REPLACE FUNCTION f()\n+  copy;\n+$$;\n+\n+GRANT f;\n";
        let file = nit_code::patch::parse(patch).pop().unwrap();
        let restated =
            json!([{"name": "f", "line": 2, "end": 4, "earlier": {"path": "a.sql", "line": 1}}]);
        assert_eq!(
            outside(&file, &restated),
            "The rest of the file, outside what it restates:\n+1  -- why\n\n+6  GRANT f;\n"
        );
    }

    /// A co-review allowed only `code` but served `diff`, `impact` and the rest has every call to
    /// them refused, and reads what it can with Read alone.
    #[test]
    fn a_jobs_allow_list_names_the_tools_it_is_served() {
        let job = Toolset {
            patch: Some(Arc::new(String::new())),
            guidelines: Some(Guidelines::default()),
        };
        assert_eq!(
            job.names(),
            [
                "impact",
                "diff",
                "read",
                "symbol",
                "search",
                "checks",
                "source",
                "guideline"
            ]
        );
        assert!(Toolset::standing().names().contains(&"review".to_owned()));
    }

    /// A change with nothing reformatted and nothing moved: `semantic_diff` is the diff itself.
    #[test]
    fn semantic_diff_is_the_diff_when_there_is_nothing_to_set_aside() {
        let patch = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -3 +3 @@\n-  throw new Response(\"x\");\n+  throw new Response(\"y\");\n";
        let quiet = json!({"noise": [], "moves": [], "additions": {"3": [[22, 1]]}, "deletions": {"3": [[22, 1]]}});
        assert_eq!(by_syntax("src/a.ts", patch, &quiet), patch);
    }

    /// The caller shapes an answer: scope, tests out, how many places from where, brief or
    /// full, which kinds of `blast_radius` rows.
    #[tokio::test]
    async fn the_caller_shapes_what_an_answer_lists() {
        let shape = Shape::of(&json!({"scope": ["src/", "!src/gen/"], "tests": false}));
        assert!(
            shape.keeps("src/a.ts") && !shape.keeps("src/gen/b.ts") && !shape.keeps("web/c.ts")
        );
        assert!(!shape.keeps("src/a.test.ts") && !shape.keeps("src/__tests__/a.ts"));
        assert!(Shape::of(&json!({"scope": "*.sql"})).keeps("db/m/1_a.sql"));
        let mut impact = json!({"symbols": [
            {"name": "a", "path": "src/a.ts", "change": ["throws"], "places": [{"path": "src/x.ts"}, {"path": "src/x.test.ts"}]},
            {"name": "b", "path": "src/b.ts", "change": ["body"], "places": []},
            {"name": "c", "path": "web/c.ts", "change": ["signature"], "places": []},
        ]});
        Shape::of(&json!({"scope": "src/", "tests": false, "kinds": ["throws", "signature"]}))
            .narrow(&mut impact);
        assert_eq!(impact["symbols"].as_array().unwrap().len(), 1, "{impact}");
        assert_eq!(
            impact["symbols"][0]["places"],
            json!([{"path": "src/x.ts"}])
        );
        let many: Value = (1..=5)
            .map(|l| json!({"path": "src/a.ts", "line": l, "text": "x"}))
            .collect();
        let page = SHAPE
            .scope(Shape::of(&json!({"limit": 2, "offset": 1})), async {
                places(&many)
            })
            .await;
        assert_eq!(
            page,
            "src/a.ts:2  x\nsrc/a.ts:3  x\n(+2 more: offset=3 for the rest)\n"
        );
        let brief = SHAPE
            .scope(Shape::of(&json!({"detail": "brief"})), async {
                places(&many)
            })
            .await;
        assert_eq!(brief, "src/a.ts (5 lines)\n");
    }

    /// The answer for a changed thrown value is what reads it; for a body change, a line.
    #[test]
    fn blast_radius_says_what_reads_a_changed_thrown_value_and_a_line_for_a_body_change() {
        let thrown = json!({"name": "requirePermissions", "uses": 252, "change": ["throws"], "places": [],
            "readers": [{"what": "status 429", "uses": 1, "places": [{"path": "docs/openapi.yaml", "line": 6, "text": "\"429\":"}]}]});
        assert_eq!(
            reach(&thrown),
            "\nrequirePermissions changed what it throws, returns or writes (throws): what reads it, not its 252 uses, is what can break:\nstatus 429 (1 line):\ndocs/openapi.yaml:6  \"429\":\n"
        );
        let body =
            json!({"name": "total", "uses": 2, "change": ["body"], "places": [], "readers": []});
        assert!(
            reach(&body).contains("total changed only inside its body"),
            "{}",
            reach(&body)
        );
    }

    #[test]
    fn a_restated_sql_function_is_shown_against_the_one_it_replaces() {
        let restated = json!([
            {"name": "complete_job", "line": 97, "earlier": {"path": "m/20261117_a.sql", "line": 13},
                "diff": "@@ -40,1 +124,1 @@\n-  SELECT 1;\n+  v := job_wip_balance(p);\n", "cut": 3},
            {"name": "job_wip_balance", "line": 52, "earlier": null, "diff": "", "cut": 0}
        ]);
        assert_eq!(
            restatements(&restated),
            "complete_job (line 97) against the definition it replaces, m/20261117_a.sql:13 (old line numbers -, new +):\n@@ -40,1 +124,1 @@\n-  SELECT 1;\n+  v := job_wip_balance(p);\n…3 more lines of difference: read_file both.\n\njob_wip_balance (line 52) is new: no earlier definition.\n\n"
        );
    }

    #[tokio::test]
    async fn the_standing_tools_offer_the_skills_as_prompts_and_a_runs_tools_dont() {
        let runs = Runs::default();
        let base = serving(runs.clone()).await;
        let standing = runs.open(Toolset::standing());
        let run = runs.open(tools(Some(Guidelines::default())));
        let ask = |run: &Opened, method: &str, params: Value| {
            let url = format!("{base}/mcp/{}", run.token);
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            let token = run.token.clone();
            async move { rpc(&url, &token, body).await.1 }
        };
        let init = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}});

        let hello = ask(&standing, "initialize", init.clone()).await;
        let instructions = hello["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("Call review first, before git diff"));
        assert!(
            hello["result"]["capabilities"]["prompts"].is_object(),
            "{hello}"
        );
        assert_eq!(
            hello["result"]["capabilities"]["tools"]["listChanged"], true,
            "a client is told the list can change: {hello}"
        );
        let listed = ask(&standing, "prompts/list", json!({})).await;
        let names: Vec<_> = listed["result"]["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, SKILLS.map(|(name, _)| name), "{listed}");
        let description = listed["result"]["prompts"][0]["description"].as_str();
        assert!(description.is_some_and(|d| d.starts_with("Review a pull request")));
        let got = ask(&standing, "prompts/get", json!({"name": "nit-review-pr"})).await;
        let body = got["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{got}"));
        assert!(
            body.contains("`impact`") && !body.starts_with("---"),
            "{body}"
        );
        // A client can't read the files beside SKILL.md, so the prompt carries them.
        for (path, file) in skill_files("nit-review-pr").into_iter().skip(1) {
            assert!(
                body.contains(&format!("\n# {path} (beside SKILL.md)\n\n{file}")),
                "{path}"
            );
        }

        let hello = ask(&run, "initialize", init).await;
        assert!(hello["result"]["instructions"].is_null(), "{hello}");
        let listed = ask(&run, "prompts/list", json!({})).await;
        assert_eq!(listed["result"]["prompts"], json!([]), "{listed}");
        let refused = ask(&run, "prompts/get", json!({"name": "nit-review-pr"})).await;
        assert!(refused["error"].is_object(), "{refused}");
    }

    #[test]
    fn with_no_review_the_handshake_tools_and_prompts_still_answer_and_a_call_says_why() {
        let ask = |method: &str, params: Value| {
            unreviewed(
                &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                "1.0.0",
                " (/ isn't a repository)",
            )
            .unwrap()
        };
        let hello = ask("initialize", json!({"protocolVersion": "2025-06-18"}));
        assert_eq!(hello["result"]["serverInfo"]["name"], "nit");
        assert!(hello["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Call review first"));
        assert_eq!(
            ask("tools/list", json!({}))["result"]["tools"][0]["name"],
            "review"
        );
        assert_eq!(
            ask("prompts/list", json!({}))["result"]["prompts"]
                .as_array()
                .map(Vec::len),
            Some(5)
        );
        let pr_body = ask("prompts/get", json!({"name": "nit-pr-body"}));
        assert!(pr_body["result"]["messages"][0]["content"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("`impact`")));
        let call = ask(
            "tools/call",
            json!({"name": TOOL, "arguments": {"op": "blast_radius"}}),
        );
        assert_eq!(call["result"]["isError"], true);
        let text = call["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(
                "No review is chosen yet (/ isn't a repository). Call review first with a target"
            ),
            "{text}"
        );
        assert!(unreviewed(&json!({"method": "notifications/initialized"}), "1", "").is_none());
    }

    /// Every file in a skill's folder ships with it, and its SKILL.md names each one, so an
    /// agent knows to read it.
    #[test]
    fn each_skill_ships_every_file_of_its_folder_and_names_them() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/skills");
        let mut on_disk: Vec<(String, String)> = std::fs::read_dir(&dir)
            .unwrap()
            .flat_map(|skill| {
                let skill = skill.unwrap().path();
                let name = skill.file_name().unwrap().to_string_lossy().into_owned();
                std::fs::read_dir(&skill).unwrap().map(move |f| {
                    let file = f.unwrap().file_name().to_string_lossy().into_owned();
                    (name.clone(), file)
                })
            })
            .collect();
        on_disk.sort();
        let mut shipped: Vec<(String, String)> = SKILLS
            .iter()
            .flat_map(|(name, _)| {
                skill_files(name)
                    .into_iter()
                    .map(|(path, _)| ((*name).to_owned(), path.to_owned()))
            })
            .collect();
        shipped.sort();
        assert_eq!(shipped, on_disk);
        for (name, path, _) in SKILL_FILES {
            let (_, skill) = SKILLS.iter().find(|(n, _)| *n == name).unwrap();
            assert!(skill.contains(&format!("`{path}`")), "{name} names {path}");
        }
    }

    /// The calls a skill shows are ones the tools take: a JSON input written after a tool's
    /// name on a line is checked against that tool, and the old single tool is gone.
    #[test]
    fn the_skills_call_only_tools_that_exist_with_inputs_they_take() {
        let tools: Vec<&str> = crate::surface::DEFS.iter().map(|d| d.name).collect();
        let texts = SKILLS
            .iter()
            .map(|(name, text)| (*name, *text))
            .chain(SKILL_FILES.iter().map(|(name, _, text)| (*name, *text)));
        let mut called = 0;
        for (name, text) in texts {
            for old in [
                "\"op\"",
                "blast_radius",
                "semantic_diff",
                "read_file",
                "multi_grep",
            ] {
                assert!(!text.contains(old), "{name} still names {old}");
            }
            for line in text.lines() {
                let mut tool = None;
                for code in line.split('`').skip(1).step_by(2) {
                    if tools.contains(&code) {
                        tool = Some(code);
                    } else if let (Some(tool), Ok(input)) =
                        (tool, serde_json::from_str::<Value>(code))
                    {
                        if input.is_object() && tool != "review" {
                            let planned = crate::surface::plan(tool, &input);
                            assert!(planned.is_ok(), "{name}: {tool} {code}: {planned:?}");
                            called += 1;
                        }
                    }
                }
            }
        }
        assert!(called >= 8, "the check reads the calls: {called}");
    }

    /// The errors the change introduces come after CI's results: not at all when CI's own
    /// typecheck ran, a setup it can't judge said as such, and "none" only when a file was read.
    #[test]
    fn the_changes_errors_follow_ci_and_never_claim_more_than_was_read() {
        let pr = json!({"status": "ready", "checks": [{"name": "Typecheck", "state": "success"}]});
        let found = json!({"errors": [{"path": "src/use.ts", "line": 2, "rule": "use", "name": "total", "message": "Expected 2 arguments, but got 1."}], "other": 1, "answered": 2, "unanswered": [], "notes": []});
        assert!(introduced(&pr, &found).contains("CI's Typecheck ran on the head commit"));
        let local = introduced(&json!({"status": "none"}), &found);
        assert!(
            local.contains(
                "src/use.ts:2  [at a use of total, which the change altered] Expected 2 arguments"
            ),
            "{local}"
        );
        assert!(
            local.contains("(1 other error in these files isn't"),
            "{local}"
        );
        let cant = introduced(
            &json!({}),
            &json!({"cantTell": "can't tell which errors are the change's: x"}),
        );
        assert!(cant.contains("Not answered: can't tell"), "{cant}");
        let unread = introduced(
            &json!({}),
            &json!({"errors": [], "answered": 0, "unanswered": ["a.ts"], "notes": []}),
        );
        assert!(!unread.contains("None on"), "{unread}");
        assert!(unread.contains("said nothing in time on: a.ts"), "{unread}");
        assert_eq!(introduced(&json!({}), &Value::Null), "");
    }

    #[test]
    fn a_cut_answer_says_how_much_and_how_to_get_the_rest() {
        assert_eq!(capped("short", 10, "x"), "short");
        assert_eq!(
            capped("0123456789abc", 10, "page it with offset"),
            "0123456789\n(cut at 10 of 13 characters: page it with offset)"
        );
    }

    /// A server that found no callers is checked against nit's reading: a call in another file
    /// means the server didn't see it; an import or the declaration's own file doesn't.
    #[test]
    fn calls_in_other_files_overrule_a_server_that_found_none() {
        let uses = |path: &str, text: &str| {
            json!({"changed": [], "untouched": [
                {"path": "src/auth.ts", "line": 1, "text": "export function requirePermissions(user) {"},
                {"path": path, "line": 2, "text": text},
            ]})
        };
        let name = "requirePermissions";
        let call = uses(
            "src/items.ts",
            "export const items = (u) => requirePermissions(u);",
        );
        assert!(called_elsewhere(&call, "src/auth.ts", name));
        let import = uses(
            "src/items.ts",
            "import { requirePermissions } from \"../auth\";",
        );
        assert!(!called_elsewhere(&import, "src/auth.ts", name));
        let own = uses("src/auth.ts", "requirePermissions(x);");
        assert!(!called_elsewhere(&own, "src/auth.ts", name));
    }

    #[test]
    fn checks_lead_with_failures_and_the_lines_they_flag() {
        let said = checks(&futures_util::FutureExt::now_or_never(Canned.github()).unwrap());
        assert_eq!(
            said,
            "1 failed, 1 running, 1 passed, 0 other.\n\nFailed: Lint: 2 errors\n  src/a.ts:526 [failure] no-raw-rounding: Use round from @shop/utils\n      more\n  log: gh run view --log-failed --job 123\n\nRunning: Build\n"
        );
        assert!(checks(&json!({"status": "no-pr"})).starts_with("No pull request"));
    }

    /// A test's assertion names what failed after its first line, and the runner's own lines about
    /// the step say nothing about the code.
    #[test]
    fn a_failed_checks_whole_message_shows_and_the_runners_noise_doesnt() {
        let github = json!({
            "status": "ready",
            "checks": [{"name": "test", "state": "failure", "summary": "", "url": ""}],
            "annotations": [
                {"check": "test", "path": "apps/shop/conformance.test.ts", "start": 40, "level": "failure", "title": "",
                 "message": "AssertionError: New conformance violations:\n\n  client.ts:526 Math.round\n  resize.ts:227 Math.round"},
                {"check": "test", "path": ".github", "start": 77, "level": "failure", "title": "",
                 "message": "Process completed with exit code 1."},
                {"check": "test", "path": ".github", "start": 1, "level": "notice", "title": "",
                 "message": "Node.js 20 actions are deprecated."}
            ]
        });
        let said = checks(&github);
        assert!(
            said.contains("AssertionError: New conformance violations:\n      client.ts:526 Math.round\n      resize.ts:227 Math.round\n"),
            "{said}"
        );
        assert!(
            !said.contains("exit code") && !said.contains("deprecated"),
            "{said}"
        );
        let long = (0..60)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let said = checks(&json!({"status": "ready",
            "checks": [{"name": "t", "state": "failure", "summary": "", "url": ""}],
            "annotations": [{"check": "t", "path": "a.ts", "start": 1, "level": "failure", "title": "", "message": long}]}));
        assert!(
            said.contains("line 40\n") && !said.contains("line 41\n"),
            "{said}"
        );
        assert!(
            said.contains("(19 more lines: read the log below)"),
            "{said}"
        );
    }

    #[test]
    fn an_empty_review_says_so_plainly() {
        assert!(no_change(&Canned)
            .starts_with("This review has no changes: feature has nothing main doesn't"));
    }

    #[test]
    fn a_quoted_query_is_tried_in_the_other_quotes_then_none() {
        assert_eq!(
            requoted("src/ \"Not found\""),
            ["src/ 'Not found'", "src/ Not found"]
        );
        assert_eq!(requoted("'x'"), ["\"x\"", "x"]);
        assert!(requoted("plain").is_empty() && requoted("\"open").is_empty());
    }

    #[test]
    fn a_line_without_the_name_moves_to_the_nearest_that_has_it() {
        let text = "fn a() {}\nlet x = 1;\n\nlet y = run(x);\nfn running() {}\n";
        assert_eq!(nearest(text, 4, "run"), Some(4));
        assert_eq!(nearest(text, 3, "run"), Some(4), "not running");
        assert_eq!(nearest(text, 1, "x"), Some(2));
        assert_eq!(nearest(text, 9, "x"), Some(4));
        assert_eq!(nearest(text, 2, "gone"), None);
    }

    #[tokio::test]
    async fn a_call_on_the_wrong_line_is_answered_for_its_names_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n\nfn run() {}\n").unwrap();
        let args = json!({"path": "a.rs", "line": 1, "name": "run"});
        let (moved, note) = on_its_line(dir.path(), &args).await;
        assert_eq!(moved["line"], 3);
        assert!(
            note.starts_with("run isn't on line 1 of a.rs; this is for line 3"),
            "{note}"
        );
        let (same, quiet) = on_its_line(
            dir.path(),
            &json!({"path": "a.rs", "line": 3, "name": "run"}),
        )
        .await;
        assert_eq!((same["line"].as_u64(), quiet.as_str()), (Some(3), ""));
    }

    #[test]
    fn semantic_diff_leaves_moved_lines_out_of_the_real_changes() {
        // Lines 1-2 moved down to 4-5; line 3 is new.
        let patch = "diff --git a/m.ts b/m.ts\n--- a/m.ts\n+++ b/m.ts\n@@ -1,4 +1,5 @@\n-a()\n-b()\n c\n d\n+e()\n+a()\n+b()\n";
        let diff = json!({"noise": [[null, null]], "moves": [{"old": [1, 2], "new": [4, 5]}], "additions": {}, "deletions": {}});
        let said = by_syntax("m.ts", patch, &diff);
        assert!(
            said.contains("- lines 1-2 only moved, unchanged, to 4-5"),
            "{said}"
        );
        assert!(said.ends_with(":\n    3+ e()\n"), "{said}");
        assert!(!said.contains("a()"), "{said}");
        assert!(
            by_syntax("x.txt", "", &Value::Null).starts_with("nit can't compare x.txt by syntax")
        );
    }

    /// A change that only adds lines has nothing to compare by token: every line is real, not
    /// "unchanged".
    #[test]
    fn a_change_that_only_adds_lines_is_all_real() {
        let patch = "diff --git a/s.ts b/s.ts\n--- a/s.ts\n+++ b/s.ts\n@@ -1,2 +1,4 @@\n a()\n+b()\n+c()\n d()\n";
        let empty = json!({"noise": [], "moves": [], "additions": {}, "deletions": {}});
        let said = by_syntax("s.ts", patch, &empty);
        assert!(!said.contains("isn't changed"), "{said}");
        // Every line is real and none moved: the diff itself says it.
        assert_eq!(said, patch);
    }

    /// The answers as they were before hits were grouped and capped: a path and a marker on
    /// every hit, its text indented under it.
    fn ungrouped(found: &Value) -> String {
        let mut out = String::new();
        for place in found.as_array().into_iter().flatten() {
            let changed = if place["changed"] == true {
                " (changed here)"
            } else {
                ""
            };
            let text = place["snippet"]
                .as_str()
                .or(place["text"].as_str())
                .unwrap_or("");
            let _ = writeln!(
                out,
                "{}:{}{changed}",
                place["path"].as_str().unwrap_or("?"),
                place["line"]
            );
            for line in text.lines() {
                let _ = writeln!(out, "    {line}");
            }
        }
        out
    }

    /// What an agent is sent for a real change, before and after nit trimmed it:
    /// `NIT_MEASURE_REPO=<checkout> NIT_MEASURE_BASE=<commit> cargo test -p nit measure --
    /// --ignored --nocapture`. Characters; a token is about four.
    #[tokio::test]
    #[ignore = "measures a real checkout"]
    async fn measure_what_an_agent_is_sent() {
        let root = std::path::PathBuf::from(std::env::var("NIT_MEASURE_REPO").unwrap());
        let base = std::env::var("NIT_MEASURE_BASE").unwrap();
        let patch = nit_repo::git::diff(&root, &base, false).await;
        let nav = nit_code::navigate::Navigator::open(&root, &base)
            .await
            .unwrap();
        let less = |before: usize, after: usize| 100 - after * 100 / before.max(1);

        let noise = nav.noise_hunks(&patch, &["layout", "commas"]).await;
        let dropped: usize = noise.values().map(std::collections::BTreeSet::len).sum();
        let sent = nit_code::tokendiff::without_hunks(&patch, &noise);
        let hunks = patch.matches("\n@@ ").count();
        println!(
            "diff: {} chars in {hunks} hunks; {dropped} only reformat; sent {} chars ({}% less)",
            patch.len(),
            sent.len(),
            less(patch.len(), sent.len())
        );

        let mut impact = nav.impact(&patch).await;
        // With NIT_MEASURE_SERVER naming a language server (`rust`, `typescript`), its
        // references are the uses, once it has loaded the project.
        if let Ok(id) = std::env::var("NIT_MEASURE_SERVER") {
            use nit_lsp::code_intel::CodeIntel;
            let adapters = nit_lsp::adapters();
            let adapter = adapters.into_iter().find(|a| a.id == id).unwrap();
            let server = Arc::new(nit_lsp::Lsp::new(adapter, &root));
            println!("by name: {} uses", impact["uses"]);
            let started = std::time::Instant::now();
            // Any question starts the server; its references count once it has read the project.
            for _ in 0..300 {
                let _ = server.document_symbols("crates/nit/src/main.rs").await;
                if server.status().await.phase == nit_lsp::Phase::Ready {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let ask = |path: String, line: u32, col: u32| {
                let server = Arc::clone(&server);
                async move {
                    let answer = server.references(&path, line, col).await;
                    if !matches!(answer, nit_lsp::code_intel::Answer::Found(_)) {
                        println!("{path}:{line}: {answer:?}");
                    }
                    answer
                }
            };
            impact = nav.impact_exact(&patch, ask).await;
            println!("the server answered after {:?}", started.elapsed());
            server.stop().await;
        }
        let symbols = impact["symbols"].as_array().cloned().unwrap_or_default();
        let before: usize = symbols
            .iter()
            .map(|s| 80 + ungrouped(&s["places"]).len())
            .sum();
        let after = radius(&impact).len();
        if std::env::var("NIT_MEASURE_SHOW").is_ok() {
            println!("{}", radius(&impact));
        }
        println!(
            "blast_radius: {} declarations, {} uses; {before} -> {after} chars ({}% less)",
            symbols.len(),
            impact["uses"],
            less(before, after)
        );

        for symbol in symbols.iter().take(5) {
            let name = symbol["name"].as_str().unwrap();
            let found = nav.references(name, &patch).await;
            let before: usize = ["changed", "untouched", "text"]
                .iter()
                .map(|k| 30 + ungrouped(&found[*k]).len())
                .sum();
            let after = capped(&uses(&found, name), MOST, "").len();
            println!(
                "references {name}: {before} -> {after} chars ({}% less)",
                less(before, after)
            );
        }
    }

    #[test]
    fn callers_without_a_language_server_keep_to_the_language_and_lead_with_calls() {
        let mut found = json!({"untouched": [
            {"path": "src/occt.cc", "line": 294, "text": "static void mesh(const Shape &s) {"},
            {"path": "crates/mesh.rs", "line": 4, "text": "pub mesh: Mesh,"},
            {"path": "web/theme.ts", "line": 9, "text": "mesh: '#fff',"},
            {"path": "src/view.cc", "line": 7, "text": "auto m = shape.mesh;"},
            {"path": "src/occt.cc", "line": 325, "text": "return mesh (shape, tolerance);"},
            {"path": "src/occt.h", "line": 3, "text": "Mesh remesh(Shape s);"},
        ]});
        assert_eq!(calls_first(&mut found, "src/occt.cc", Some(294), "mesh"), 2);
        let lines: Vec<_> = found["untouched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["line"].as_u64().unwrap())
            .collect();
        assert_eq!(lines, [325, 7, 3], "the declaration isn't a caller");
        assert!(!is_call("Mesh remesh(Shape s);", "mesh"));
    }
}
