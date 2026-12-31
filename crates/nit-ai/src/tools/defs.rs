//! The tools an agent sees: one job each, a typed input, and a description that starts with the
//! words an agent searches for.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::Run;
use crate::comments::CommentIn;
use crate::desk::{CommentsIn, ReplyIn};

/// How much an answer says: `concise` (the default: what you act on next) or `detailed` (every
/// place and every row).
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    #[default]
    Concise,
    Detailed,
}

/// Files to keep: one or several path prefixes or `*.ext`, `!` to leave one out.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(
    untagged,
    expecting = "scope to be a path or a glob (\"src/\", \"*.ts\", \"!test/\"), or a list of them"
)]
pub enum Scope {
    One(String),
    Many(Vec<String>),
}

impl Scope {
    /// Every path or glob it names.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        match self {
            Self::One(s) => vec![s.clone()],
            Self::Many(s) => s.clone(),
        }
    }
}

/// The options every tool takes.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct Options {
    /// `concise` (default) or `detailed`.
    pub detail: Option<Detail>,
    /// Places listed under each heading (40 by default).
    pub limit: Option<u32>,
    /// Continue a cut answer from here: the offset it gave.
    pub offset: Option<u32>,
    /// Keep only these files: "src/", "*.ts", or a list; "!test/" leaves one out.
    pub scope: Option<Scope>,
    /// false leaves test files out.
    pub tests: Option<bool>,
}

/// `review`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReviewIn {
    /// What to review: a pull request number or URL, a branch, a repository folder ("~/code/app"),
    /// "open" for the review shown in nit, or "here" for this folder's branch. Left out: the
    /// review the tools answer for now, this folder's branch at first.
    pub target: Option<String>,
    /// Compare a folder's checked-out branch against this branch or commit (e.g. "origin/develop").
    /// Only with a folder target or "here"; a branch or pull request picks its own base.
    pub base: Option<String>,
    /// The branch a folder must have checked out. Fails without switching branches when another
    /// one is checked out. Only with a folder target or "here".
    pub branch: Option<String>,
    #[serde(flatten)]
    pub options: Options,
}

/// `impact`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImpactIn {
    /// Kinds of change to list: signature, returns, throws, literal, body. All by default.
    pub kinds: Option<Vec<String>>,
    #[serde(flatten)]
    pub options: Options,
}

/// `diff`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DiffIn {
    /// The changed file's path, or a list of them. Left out: the whole change, migrations and
    /// the files impact lists first, tests and docs last (page on with offset).
    pub at: Option<Scope>,
    #[serde(flatten)]
    pub options: Options,
}

/// `read`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadIn {
    /// "path:start-end" for those lines, "path:line" for the lines around one, "path" for the
    /// file's declarations with their lines.
    pub at: String,
    #[serde(flatten)]
    pub options: Options,
}

/// `symbol`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymbolIn {
    /// The identifier: a function, type, variable or SQL function name.
    pub name: String,
    /// Where it is written, "path:line": its declaration, callers and type are found from
    /// there. Without it, only its uses.
    pub at: Option<String>,
    /// What to tell: definition, uses, callers, type. Default: definition and uses.
    pub show: Option<Vec<String>>,
    /// true when `at`'s line is in the file as it was before the change.
    pub old: Option<bool>,
    #[serde(flatten)]
    pub options: Options,
}

/// `search`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchIn {
    /// One or several texts to find (literal unless `regex`); several at once answer per text.
    #[serde(default)]
    pub find: Vec<String>,
    /// Code to find by its shape instead of its text, metavariables standing for any node:
    /// "throw new Response($$$)", "try { $$$ } catch ($E) { $$$ }", "$X.status === 429", "postReceipt($A, $B)",
    /// "process.env.$KEY". Comments and strings don't match.
    pub pattern: Option<String>,
    /// The pattern's language when it alone doesn't say ("tsx", "python", "rust").
    pub lang: Option<String>,
    /// true when `find` holds one regular expression.
    pub regex: Option<bool>,
    /// true to find files by name instead of text.
    pub files: Option<bool>,
    #[serde(flatten)]
    pub options: Options,
}

/// `checks`'s input.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ChecksIn {
    #[serde(flatten)]
    pub options: Options,
}

/// `source`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SourceIn {
    /// The dependency: its name, with an ecosystem when not the checkout's own (npm:, cargo:,
    /// go:, pypi:) and a version when you mean one: "inngest@3.21.0".
    pub package: String,
    /// Text to find in it.
    pub find: Option<String>,
    /// A file in it to read: "path" or "path:start-end".
    pub at: Option<String>,
    #[serde(flatten)]
    pub options: Options,
}

/// `execute`'s input.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExecuteIn {
    /// The body of an async function, in JavaScript or TypeScript: it awaits `tools.<name>(input)`
    /// and returns what you want back.
    pub program: String,
}

/// `guideline`'s input (a co-review's own tools only).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GuidelineIn {
    /// A guideline's path from the <guidelines> list.
    pub at: String,
}

/// Which tool a definition is: what a call to it runs is matched on this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Review,
    Impact,
    Diff,
    Read,
    Symbol,
    Search,
    Checks,
    Source,
    Guideline,
    Execute,
    Comment,
    Comments,
    Reply,
}

/// One tool: its name, title, description, input type, which runs are served it, and whether it
/// reaches the network.
pub struct Def {
    pub tool: Tool,
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    /// An input in the form it takes, shown with a mistake in one.
    pub example: &'static str,
    /// The runs that are served it.
    pub on: &'static [Run],
    /// It reads GitHub or a package registry, not only the checkout.
    pub open_world: bool,
    /// It changes nothing: every one but `comment` and `reply`.
    pub read_only: bool,
    /// Loaded upfront in clients that defer the rest (`anthropic/alwaysLoad`): what an agent
    /// would otherwise reach `git diff` and `cat` for.
    pub upfront: bool,
}

const STANDING: &[Run] = &[Run::Standing];
const CODE: &[Run] = &[Run::Standing, Run::Review];
const EVERY: &[Run] = &[Run::Standing, Run::Review, Run::Guide];

fn schema<T: JsonSchema>() -> Value {
    let generator = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    let mut schema = generator.into_root_schema_for::<T>().to_value();
    if let Some(map) = schema.as_object_mut() {
        for key in ["$schema", "title", "description"] {
            map.remove(key);
        }
    }
    tidy(&mut schema);
    schema
}

/// A schema without what costs a client tokens and tells an agent nothing: number formats and
/// bounds, the line breaks of the doc comments the descriptions come from, and the `null` an
/// optional field may be (leaving it out says the same).
fn tidy(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("format");
            map.remove("minimum");
            if let Some(Value::Array(types)) = map.get("type") {
                let kept: Vec<Value> = types.iter().filter(|t| *t != "null").cloned().collect();
                if let [one] = kept.as_slice() {
                    map.insert("type".into(), one.clone());
                }
            }
            if let Some(Value::Array(values)) = map.get_mut("enum") {
                values.retain(|v| !v.is_null());
            }
            // `anyOf: [the field, null]`: the field, under the outer description.
            if let Some(Value::Array(any)) = map.get("anyOf") {
                if let [field, null] = any.as_slice() {
                    if null.get("type") == Some(&json!("null")) {
                        let mut field = field.clone();
                        if let Some(inner) = field.as_object_mut() {
                            inner.remove("description");
                            map.remove("anyOf");
                            for (k, v) in std::mem::take(inner) {
                                map.entry(k).or_insert(v);
                            }
                        }
                    }
                }
            }
            if let Some(Value::String(d)) = map.get_mut("description") {
                *d = d.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            map.values_mut().for_each(tidy);
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        _ => {}
    }
}

/// The tools, in the order a review uses them.
pub const DEFS: [Def; 13] = [
    Def {
        tool: Tool::Review,
        name: "review",
        title: "Review a pull request or branch",
        description: "Start a code review here, before git diff. For the checked-out branch (\"here\" or a folder path), a pull request (number or URL) or a branch, one call returns the changed files, the description, and what a plain diff hides: migrations dated before the base's newest, restated SQL functions diffed against the definition they replace, specs and code that read a changed status or message, the repository's rules for the changed files, and failing CI. For a folder, base compares its branch against another branch or commit (e.g. \"origin/develop\") and branch checks the folder is on that branch without switching it. The other nit tools then answer for that change.",
        schema: schema::<ReviewIn>,
        example: r#"{"target": "/path/to/worktree", "base": "origin/develop", "branch": "feature/example"}"#,
        on: STANDING,
        open_world: true,
        read_only: true,
        upfront: true,
    },
    Def {
        tool: Tool::Impact,
        name: "impact",
        title: "What a change can break",
        description: "What a code change can break, by the kind of change: a changed signature or return lists its callers; a changed thrown value, status, message or string lists what reads it (status checks, catches, message matches, and the OpenAPI or JSON specs that declare it), not its callers; a change inside a body is counted, not listed. Each row says how its uses were found: exact (a language server), by-name (the name matches and no import settled which declaration), by-string (a SQL function: lines of SQL and string literals naming it). Also flags a new migration dated before the base's newest.",
        schema: schema::<ImpactIn>,
        example: r#"{"kinds": ["throws"], "scope": "src/"}"#,
        on: CODE,
        open_world: false,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Diff,
        name: "diff",
        title: "What really changed",
        description: "Use instead of git diff. With no at, the whole change: migrations and the files impact lists first, tests and docs last, paged with offset. With at (a path or a list), those files. By syntax: hunks that only reformat and blocks that only moved are set aside, the changed tokens marked «so»; a migration's restated SQL function is its difference from the definition it replaces, not the copy.",
        schema: schema::<DiffIn>,
        example: r#"{"at": "src/pay.ts"}"#,
        on: EVERY,
        open_world: false,
        read_only: true,
        upfront: true,
    },
    Def {
        tool: Tool::Read,
        name: "read",
        title: "Read a file's lines or declarations",
        description: "Read a file of the checkout: lines with their numbers (\"path:start-end\", or \"path:line\" for the lines around one), or with just \"path\" its declarations and where each is. Use instead of cat, sed or an editor's open.",
        schema: schema::<ReadIn>,
        example: r#"{"at": "src/pay.ts:40-90"}"#,
        on: CODE,
        open_world: false,
        read_only: true,
        upfront: true,
    },
    Def {
        tool: Tool::Symbol,
        name: "symbol",
        title: "Find a name's definition, uses and callers",
        description: "Everything about one name: where it is declared (through imports, renames and re-exports), every use in code (not comments or strings, the change's lines first), its callers, and its type and docs. Exact from a language server where one runs, else nit's own reading of imports and syntax; the answer says which.",
        schema: schema::<SymbolIn>,
        example: r#"{"name": "postReceipt", "at": "src/receipts.ts:120"}"#,
        on: CODE,
        open_world: false,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Search,
        name: "search",
        title: "Search the repository's text or file names",
        description: "Search the whole repository for text: one or several literal texts at once (each line tagged with the texts it holds, and a count for each, none included), or a regular expression; or file names; or code by its shape (pattern, ast-grep's: who throws `new Response($$$)`, who catches `try { $$$ } catch ($E) { $$$ }`, who compares `$X.status === 429`, calls `f($A, $B)` with two arguments, reads `process.env.$KEY`), which skips comments and strings. Narrow with scope (\"src/\", \"*.ts\", \"!test/\"). For a name's uses, symbol.",
        schema: schema::<SearchIn>,
        example: r#"{"find": ["Rate limit exceeded", "status === 429"], "scope": "src/"}"#,
        on: CODE,
        open_world: false,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Checks,
        name: "checks",
        title: "The pull request's CI results",
        description: "The pull request's CI checks, failures first, each with the lines it flags and the failing job's log lines. On a branch with no pull request it says so.",
        schema: schema::<ChecksIn>,
        example: "{}",
        on: CODE,
        open_world: true,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Source,
        name: "source",
        title: "A dependency's own source code",
        description: "A dependency's own source at the version the project uses: the installed copy (node_modules, the cargo registry, Go's module cache, a virtualenv), else its repository at that version's tag when allowed. Find text in it, read a file of it, or with neither see where it is and its top level. Check what a library returns, throws or defaults to.",
        schema: schema::<SourceIn>,
        example: r#"{"package": "inngest", "find": "NonRetriableError"}"#,
        on: CODE,
        open_world: true,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Guideline,
        name: "guideline",
        title: "Read a project guideline",
        description: "Read one of the project's guidelines in full, as the base branch has it (a path from the <guidelines> list).",
        schema: schema::<GuidelineIn>,
        example: r#"{"at": "AGENTS.md"}"#,
        on: &[Run::Review],
        open_world: false,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Execute,
        name: "execute",
        title: "Run a program over nit's tools",
        description: "Run a JavaScript or TypeScript program over nit's tools that read, when a question takes many calls: every changed file's diff, then the callers of what changed in each. The program is the body of an async function: tools.diff, tools.read, tools.symbol, tools.search, tools.impact, tools.checks and tools.source each take that tool's input and resolve to its data (objects with path and line, not text), or throw why. Only what the program returns, and what console.log printed, comes back: return the fields and rows you need. return types(\"symbol\") gives a tool's data as TypeScript. No files, network, imports or timers; up to 60 tool calls, 4 at once, within 2 minutes. For one call, use the tool itself.",
        schema: schema::<ExecuteIn>,
        example: r#"{"program": "const { files } = await tools.diff({});\nreturn files.filter(f => f.added > 50).map(f => f.path);"}"#,
        on: CODE,
        open_world: true,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Comment,
        name: "comment",
        title: "Add draft review comments in nit",
        description: "Write review comments into nit as drafts, on the lines of the diff they are about: the reviewer sees each in nit and accepts, edits or dismisses it. Nothing is posted to GitHub. Use when asked to add, draft, leave or save comments or findings in nit, or in the review. Give them all in one call; the answer says which were added, and why one was not (its line isn't in the diff).",
        schema: schema::<CommentIn>,
        example: r#"{"comments": [{"at": "src/pay.ts:12", "body": "question: what if it is empty?"}]}"#,
        on: STANDING,
        open_world: false,
        read_only: false,
        upfront: false,
    },
    Def {
        tool: Tool::Comments,
        name: "comments",
        title: "The reviewer's comments for you to work through",
        description: "The reviewer's comments in nit on this branch, for you to work through: each with its id, its lines, what it asks, and the thread so far. For each, change the code, then reply. Waits up to 5 minutes for one when none is open: call it again after replying to keep listening. Use when asked to work through, fix or address the comments or the review in nit.",
        schema: schema::<CommentsIn>,
        example: "{}",
        on: STANDING,
        open_world: false,
        read_only: true,
        upfront: false,
    },
    Def {
        tool: Tool::Reply,
        name: "reply",
        title: "Answer one of the reviewer's comments",
        description: "Answer a comment from comments, by its id, once you've changed the code for it: say what you did, briefly, or ask what you need to know. nit shows it under the comment with the files you changed since your last answer; the reviewer resolves it or answers you.",
        schema: schema::<ReplyIn>,
        example: r#"{"id": "c_1a2b3c", "body": "Read once into a OnceLock; the tests pass."}"#,
        on: STANDING,
        open_world: false,
        read_only: false,
        upfront: false,
    },
];

/// The tool `name` names, served or not.
#[must_use]
pub fn named(name: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.name == name)
}

/// The tool definition a client lists, with its annotations.
#[must_use]
pub fn tool(def: &Def) -> rmcp::model::Tool {
    let schema = (def.schema)();
    let mut hints = rmcp::model::ToolAnnotations::new()
        .read_only(def.read_only)
        .open_world(def.open_world);
    if !def.read_only {
        // Asked twice it adds nothing new, and it takes nothing away.
        hints = hints.destructive(false).idempotent(true);
    }
    let mut tool = rmcp::model::Tool::new(
        def.name,
        def.description,
        Arc::new(schema.as_object().cloned().unwrap_or_default()),
    )
    .with_title(def.title)
    .annotate(hints);
    if def.upfront {
        let mut meta = rmcp::model::MetaObject::new();
        meta.insert("anthropic/alwaysLoad".into(), json!(true));
        tool = tool.with_meta(meta);
    }
    tool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_schema_a_title_and_says_whether_it_only_reads() {
        for def in &DEFS {
            let t = tool(def);
            let v = serde_json::to_value(&t).unwrap();
            assert_eq!(v["inputSchema"]["type"], "object", "{}", def.name);
            let schema = v["inputSchema"].to_string();
            assert!(!schema.contains("null"), "{}: {schema}", def.name);
            let reads = !["comment", "reply"].contains(&def.name);
            assert_eq!(v["annotations"]["readOnlyHint"], reads, "{}", def.name);
            if !reads {
                assert_eq!(v["annotations"]["destructiveHint"], false, "{}", def.name);
            }
            assert!(v["title"].is_string(), "{}", def.name);
            assert!(
                def.description.len() <= 1024,
                "{} is {} long",
                def.name,
                def.description.len()
            );
        }
        let review = serde_json::to_value(tool(&DEFS[0])).unwrap();
        assert_eq!(review["_meta"]["anthropic/alwaysLoad"], true);
    }
}
