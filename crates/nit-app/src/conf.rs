//! Every setting is one key in `~/.config/nit/config.toml`, and `Config` is the only place one is
//! defined: reading and writing the file, the checks, the JSON schema editors complete from, and
//! the page's settings list all come from it. Secrets stay in the keychain; state that isn't a
//! setting (viewed files, drafts, panel widths) stays in nit's database.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use globset::{Glob, GlobBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::store::Store;
use crate::sync::lock;
use crate::term;

/// `~/.config/nit/config.toml`, or under `XDG_CONFIG_HOME`.
#[must_use]
pub fn user_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| crate::store::home().join(".config"), PathBuf::from);
    base.join("nit").join("config.toml")
}

/// One of your patterns (`files.*` in config.toml), read as .gitignore reads it: `*` stays
/// inside a folder, `**` crosses them, a pattern without a slash matches at any depth, and a
/// name matches the file of that name and, as a folder, everything under it ("vendor" is
/// "vendor/**" too; "vendor/" is only the folder). So one pattern is one or two globs.
///
/// # Errors
/// When it isn't a glob.
pub fn globs(pattern: &str) -> Result<Vec<Glob>, globset::Error> {
    let anywhere = !pattern.trim_end_matches('/').contains('/');
    let only_folder = pattern.ends_with('/');
    let path = pattern.trim_end_matches('/');
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = if anywhere {
        format!("**/{path}")
    } else {
        path.to_owned()
    };
    let build = |glob: &str| GlobBuilder::new(glob).literal_separator(true).build();
    let under = build(&format!("{path}/**"))?;
    // "dist/**" already says everything under it; a folder pattern is never a file.
    if only_folder || path.ends_with("/**") {
        return if only_folder {
            Ok(vec![under])
        } else {
            Ok(vec![build(&path)?])
        };
    }
    Ok(vec![build(&path)?, under])
}

/// A unit enum, kebab-case in the file.
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $first:ident $(, $rest:ident)* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name {
            #[default]
            $first,
            $($rest,)*
        }
    };
}

choice!(Mode {
    System,
    Light,
    Dark
});
choice!(Layout { Split, Unified });
choice!(Inline {
    Syntax,
    Words,
    Chars,
    Off
});
choice!(Markers {
    Bars,
    Classic,
    None
});
choice!(
    /// What runs AI. `auto`: nit's own engine when a key or a model server is saved for it, else
    /// Claude Code, as before there was an engine.
    Reviewer {
        Auto,
        Nit,
        Claude,
        Codex,
        Acp
    }
);
choice!(
    /// Whose API nit's own engine calls. `auto`: the first one saved, in this order.
    Provider {
        Auto,
        Anthropic,
        Openai,
        Compatible
    }
);
choice!(SignIn { Account, ApiKey });
choice!(ClaudeModel {
    Default,
    Opus,
    Sonnet,
    Haiku
});
choice!(ClaudeEffort {
    Default,
    Low,
    Medium,
    High,
    Xhigh,
    Max
});
choice!(CodexEffort {
    Default,
    Low,
    Medium,
    High,
    Xhigh
});

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Config {
    pub appearance: Appearance,
    pub diff: Diff,
    pub ai: Ai,
    pub github: Github,
    pub commands: Commands,
    pub files: Files,
    pub updates: Updates,
    pub server: Server,
    pub notifications: Notifications,
    /// Your keys for the page's actions, by action id, in nit's notation: "c", "C" for ⇧C,
    /// "Mod+j" (⌘ on a Mac, Ctrl elsewhere), "g d" for one key after another.
    pub keys: BTreeMap<String, Vec<String>>,
    /// Language servers of your own, by an id you choose, for languages nit has none for.
    pub language_servers: BTreeMap<String, LanguageServer>,
    /// Per repository, by its origin (host/owner/name) or, without one, its path.
    pub repo: BTreeMap<String, Repo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Appearance {
    /// Light, dark, or the system's.
    pub theme: Mode,
    /// The theme in light mode.
    pub light_theme: String,
    /// The theme in dark mode.
    pub dark_theme: String,
    /// Code size in points.
    #[schemars(range(min = 10, max = 18))]
    pub code_size: f64,
    /// Wrap long lines.
    pub wrap: bool,
    /// nit's icon in the menu bar while its server runs, on a Mac.
    pub menu_bar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Mode::System,
            light_theme: "night-owl-light".into(),
            dark_theme: "vesper".into(),
            code_size: 12.5,
            wrap: false,
            menu_bar: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Diff {
    /// Side by side, or one column.
    pub layout: Layout,
    /// What a changed line highlights: syntax-aware changes, words, characters, or nothing.
    pub inline_changes: Inline,
    /// How changed lines are marked in the gutter.
    pub line_markers: Markers,
    /// Follow the reading guide's file order.
    pub guide_order: bool,
    pub hide: Hide,
}

impl Default for Diff {
    fn default() -> Self {
        Self {
            layout: Layout::Split,
            inline_changes: Inline::Syntax,
            line_markers: Markers::Bars,
            guide_order: true,
            hide: Hide::default(),
        }
    }
}

/// What the file list and diffs leave out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Hide {
    /// Generated files (lockfiles, build output).
    pub generated: bool,
    /// Test files.
    pub tests: bool,
    /// Documentation.
    pub docs: bool,
    /// Files you marked viewed.
    pub viewed: bool,
    /// Whitespace-only changes.
    pub whitespace: bool,
    /// Changes that only move line breaks.
    pub line_breaks: bool,
    /// A trailing comma added or removed.
    pub trailing_commas: bool,
    /// Imports that only changed order.
    pub import_order: bool,
}

impl Default for Hide {
    fn default() -> Self {
        Self {
            generated: true,
            tests: false,
            docs: false,
            viewed: false,
            whitespace: false,
            line_breaks: false,
            trailing_commas: false,
            import_order: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Ai {
    /// Which agent reviews.
    pub reviewer: Reviewer,
    /// Nitpicks in co-review.
    pub nits: bool,
    /// When an agent asks for a dependency's source that this machine hasn't installed, clone
    /// the package's repository at that version into nit's own folder.
    pub fetch_sources: bool,
    /// When an agent's tools ask about a file, start the language server installed for it, for
    /// that review only, if it runs nothing of the branch's own (no build files).
    pub start_language_servers: bool,
    pub nit: Nit,
    pub claude: Claude,
    pub codex: Codex,
    pub acp: Acp,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            reviewer: Reviewer::Auto,
            nits: true,
            fetch_sources: true,
            start_language_servers: true,
            nit: Nit::default(),
            claude: Claude::default(),
            codex: Codex::default(),
            acp: Acp::default(),
        }
    }
}

/// nit's own engine: a model through its provider's API on a key saved in the keychain, with
/// nothing to install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Nit {
    /// Whose API it calls: Anthropic's or `OpenAI`'s on their keys, or a server that speaks
    /// `OpenAI`'s chat API at `url`.
    pub provider: Provider,
    /// The model, as the provider names it; empty is Claude Opus on Anthropic (`opus`, `sonnet`
    /// and `haiku` name Claude's). `OpenAI` and a model server have no default.
    #[schemars(length(max = 200))]
    pub model: String,
    /// The address of a server that speaks `OpenAI`'s chat API, up to its version:
    /// `http://localhost:11434/v1` (Ollama), `http://localhost:1234/v1` (LM Studio),
    /// `https://openrouter.ai/api/v1`.
    #[schemars(length(max = 300), regex(pattern = r"^(https?://\S+)?$"))]
    pub url: String,
    /// How hard it thinks, where the provider has a say; default is the provider's own.
    pub effort: ClaudeEffort,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Claude {
    /// Your Claude account, or an API key kept in the keychain.
    pub sign_in: SignIn,
    /// The model; default is Claude Code's own.
    pub model: ClaudeModel,
    /// How hard it thinks; default is Claude Code's own.
    pub effort: ClaudeEffort,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Codex {
    /// Your `ChatGPT` account, or an API key kept in the keychain.
    pub sign_in: SignIn,
    /// The model; empty is Codex's own default.
    #[schemars(length(max = 64))]
    pub model: String,
    /// How hard it thinks; default is Codex's own.
    pub effort: CodexEffort,
}

/// Any other agent, when `reviewer` is `acp`: one that speaks the Agent Client Protocol.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Acp {
    /// An agent nit knows by name, as the ACP registry lists it: `opencode`, `antigravity-acp`.
    /// nit starts it with its own command; empty to use `command`.
    #[schemars(length(max = 64))]
    pub agent: String,
    /// The command that starts any other agent in ACP mode: `my-agent --acp`.
    #[schemars(length(max = 300))]
    pub command: String,
    /// Its model, by the value the agent lists; empty is the agent's own. Settings lists what
    /// the agent offers.
    #[schemars(length(max = 200))]
    pub model: String,
    /// How hard it thinks, by the value the agent lists; empty is the agent's own.
    #[schemars(length(max = 200))]
    pub effort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Github {
    /// How often an open pull request is checked for changes while its page is visible, in
    /// seconds; 0 is never.
    #[schemars(range(max = 600))]
    pub poll_seconds: u64,
    /// Keep the files you mark viewed the same in nit and on the pull request, where only you see
    /// them.
    pub sync_viewed: bool,
}

impl Default for Github {
    fn default() -> Self {
        Self {
            poll_seconds: 30,
            sync_viewed: true,
        }
    }
}

/// How nit keeps itself up to date.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Updates {
    /// Install a newer nit by itself, once no AI job is running. A Homebrew install is never
    /// updated for you.
    pub auto_install: bool,
}

/// nit's server, which every review and the menu bar icon are served by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Server {
    /// Keep running with no review open, so the menu bar icon and notifications stay. Off, the
    /// server stops once no review is open and nothing has asked for ten minutes.
    pub keep_running: bool,
}

impl Default for Server {
    fn default() -> Self {
        Self { keep_running: true }
    }
}

/// What nit tells you on your device (the system's notifications) while you are away from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Notifications {
    /// Any notification at all.
    pub enabled: bool,
    /// A newer nit is out.
    pub updates: bool,
    /// A co-review, a reading order or applying comments finished or failed.
    pub ai: bool,
    /// A pull request asks for your review.
    pub review_requests: bool,
    /// A pull request you have open in nit: its checks failed, it got new comments or a new push.
    pub pull_requests: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true,
            updates: true,
            ai: true,
            review_requests: true,
            pull_requests: true,
        }
    }
}

/// Shell commands nit runs instead of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Commands {
    /// Checks out a pull request; {number}, {owner} and {name} are filled in.
    pub checkout: String,
    /// Opens a file at a line; {file} and {line} are filled in.
    pub editor: String,
}

/// Your own patterns for what a file is, beside what the repository's .gitattributes and nit's
/// conventions say. A glob as in .gitignore, matched against the path from the repository's
/// root: "dist/**", "**/*.pb.go", "CHANGELOG.md". Yours win over both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Files {
    /// Files that count as generated.
    pub generated: Vec<String>,
    /// Files that count as tests.
    pub tests: Vec<String>,
    /// Files that count as docs.
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Repo {
    /// The language servers that answer for this repository; none means nit's own reading.
    pub language_servers: Vec<String>,
}

/// A language server nit doesn't know. Like nit's own, it answers once you turn it on for a
/// repository. Only your config.toml can declare one, never a repository's files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct LanguageServer {
    /// What nit calls it; empty is its id.
    pub name: String,
    /// The program, by name on your PATH or by its full path, then its arguments:
    /// `["elixir-ls", "--stdio"]`.
    pub command: Vec<String>,
    /// The file extensions it serves, without the dot, each with its LSP language id:
    /// `{ ex = "elixir", heex = "phoenix-heex" }`.
    pub extensions: BTreeMap<String, String>,
    /// What the server is sent as `initializationOptions` when it starts.
    pub initialization_options: Map<String, Value>,
}

impl Config {
    /// The language servers you declared, without those `read` reports as wrong.
    #[must_use]
    pub fn declared_servers(&self) -> Vec<nit_lsp::Declared> {
        let declared = self.language_servers.iter();
        declared.filter_map(|(id, s)| s.declared(id).ok()).collect()
    }
}

impl LanguageServer {
    fn declared(&self, id: &str) -> Result<nit_lsp::Declared, String> {
        nit_lsp::Declared::new(
            id,
            &self.name,
            &self.command,
            &self.extensions,
            &self.initialization_options,
        )
    }
}

// ---------- the schema

/// The JSON schema of config.toml, subschemas inline so a key's rules sit under its path.
#[must_use]
pub fn schema() -> &'static Value {
    static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
        let generator = schemars::generate::SchemaSettings::draft2020_12()
            .with(|s| s.inline_subschemas = true)
            .into_generator();
        let mut schema = generator.into_root_schema_for::<Config>().to_value();
        schema["title"] = "nit's config.toml".into();
        schema
    });
    &SCHEMA
}

static VALIDATOR: LazyLock<Option<jsonschema::Validator>> =
    LazyLock::new(|| jsonschema::validator_for(schema()).ok());

/// The schema under `path`, through properties and maps.
fn schema_at<'a>(mut node: &'a Value, path: &[String]) -> Option<&'a Value> {
    for seg in path {
        node = node
            .get("properties")
            .and_then(|p| p.get(seg))
            .or_else(|| node.get("additionalProperties").filter(|a| a.is_object()))?;
    }
    Some(node)
}

/// Whether the schema node is a table of further keys, not a value. A table that takes anything
/// (a server's `initialization-options`) is one value.
fn is_table(node: &Value) -> bool {
    node.get("type") == Some(&json!("object"))
        && node.get("additionalProperties") != Some(&json!(true))
}

/// Every key the schema defines, in its order; maps (`keys`, `repo`) aren't expanded.
fn fixed_leaves(node: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    let Some(props) = node.get("properties").and_then(Value::as_object) else {
        return;
    };
    for (k, sub) in props {
        path.push(k.clone());
        if sub.get("properties").is_some() {
            fixed_leaves(sub, path, out);
        } else if sub.get("additionalProperties").is_none() {
            out.push(path.clone());
        }
        path.pop();
    }
}

// ---------- keys as text

/// A key path as config.toml writes it: `diff.hide.tests`, `repo."github.com/a/b".language-servers`.
#[must_use]
pub fn dotted(path: &[String]) -> String {
    path.iter()
        .map(|s| {
            if !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                s.clone()
            } else {
                Value::from(s.as_str()).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The other way: `repo."a.b".x` is `["repo", "a.b", "x"]`.
fn undotted(key: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = key;
    while !rest.is_empty() {
        let (seg, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"')?;
            (quoted[..end].to_owned(), &quoted[end + 1..])
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            (rest[..end].to_owned(), &rest[end..])
        };
        if seg.is_empty() {
            return None;
        }
        out.push(seg);
        rest = match after.strip_prefix('.') {
            Some(r) if !r.is_empty() => r,
            None if after.is_empty() => after,
            _ => return None,
        };
    }
    (!out.is_empty()).then_some(out)
}

fn get_at<'a>(mut v: &'a Value, path: &[String]) -> Option<&'a Value> {
    for seg in path {
        v = v.get(seg)?;
    }
    Some(v)
}

fn set_at(v: &mut Value, path: &[String], value: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut node = v;
    for seg in parents {
        if !node.get(seg).is_some_and(Value::is_object) {
            node[seg.as_str()] = json!({});
        }
        node = &mut node[seg.as_str()];
    }
    node[last.as_str()] = value;
}

fn remove_at(v: &mut Value, path: &[String]) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut node = v;
    for seg in parents {
        let Some(next) = node.get_mut(seg) else {
            return;
        };
        node = next;
    }
    if let Some(map) = node.as_object_mut() {
        map.remove(last);
    }
}

// ---------- checks beyond the schema

/// The page's action ids, read from its source when nit is built, so the two can't drift.
static ACTIONS: LazyLock<BTreeSet<&'static str>> = LazyLock::new(|| {
    static SOURCE: &str = include_str!("../../../web/commands/actions.tsx");
    let re = regex::Regex::new(r#"\bid: "([a-z0-9-]+)""#).ok();
    re.map_or_else(BTreeSet::new, |re| {
        re.captures_iter(SOURCE)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .collect()
    })
});

const MODIFIERS: &[&str] = &[
    "Mod", "Ctrl", "Control", "Alt", "Option", "Shift", "Meta", "Cmd", "Command",
];
const NAMED: &[&str] = &[
    "Esc",
    "Escape",
    "Enter",
    "Tab",
    "Space",
    "Backspace",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

/// Whether `k` is a key in nit's notation: steps split by a space, each modifiers and one key.
fn is_key(k: &str) -> bool {
    !k.is_empty()
        && k.split(' ').all(|step| {
            let mut parts: Vec<&str> = step.split('+').collect();
            // "Mod++" ends in a plus key.
            if step.ends_with("++") {
                parts.truncate(parts.len() - 2);
                parts.push("+");
            }
            let Some(key) = parts.pop() else { return false };
            parts.iter().all(|m| MODIFIERS.contains(m))
                && (key.chars().count() == 1 || NAMED.contains(&key))
        })
}

/// What the schema can't say: action ids, key notation, language server ids.
fn extra(path: &[String], value: &Value, config: &Config) -> Result<(), String> {
    match path {
        [keys, action] if keys == "keys" => {
            if !ACTIONS.is_empty() && !ACTIONS.contains(action.as_str()) {
                return Err(format!("there's no action \"{action}\""));
            }
            for k in value.as_array().into_iter().flatten() {
                let k = k.as_str().unwrap_or_default();
                if !is_key(k) {
                    return Err(format!("\"{k}\" isn't a key nit knows"));
                }
            }
            Ok(())
        }
        [files, _] if files == "files" => {
            for g in value.as_array().into_iter().flatten() {
                let g = g.as_str().unwrap_or_default();
                globs(g).map_err(|e| format!("\"{g}\" isn't a pattern: {}", e.kind()))?;
            }
            Ok(())
        }
        [repo, _, servers] if repo == "repo" && servers == "language-servers" => {
            let ids = value.as_array().map_or(&[][..], Vec::as_slice);
            unknown_servers(ids, config).map_or(Ok(()), |(_, message)| Err(message))
        }
        _ => Ok(()),
    }
}

/// The ids among `ids` that are neither nit's own servers nor ones you declared, and what to say
/// of them; `None` when nit knows them all.
fn unknown_servers(ids: &[Value], config: &Config) -> Option<(Vec<String>, String)> {
    let mut known: Vec<String> = nit_lsp::adapters()
        .iter()
        .map(|a| a.id.to_owned())
        .collect();
    known.extend(config.declared_servers().iter().map(|d| d.id().to_owned()));
    let unknown: Vec<String> = ids
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| !known.iter().any(|k| k == id))
        .map(str::to_owned)
        .collect();
    let named: Vec<String> = unknown.iter().map(|id| format!("\"{id}\"")).collect();
    let message = format!(
        "no language server {} (known: {})",
        named.join(", "),
        known.join(", ")
    );
    (!unknown.is_empty()).then_some((unknown, message))
}

/// A repository's `language-servers` without the ids nit doesn't know, and what to say of those:
/// a typo, or a server you no longer declare, doesn't turn the others off.
fn known_servers_only(config: &Value, path: &[String], value: &Value) -> Option<(Value, String)> {
    let [repo, _, servers] = path else {
        return None;
    };
    if repo != "repo" || servers != "language-servers" {
        return None;
    }
    let ids = value.as_array()?;
    let config: Config = serde_json::from_value(config.clone()).ok()?;
    let (unknown, message) = unknown_servers(ids, &config)?;
    let is_unknown = |id: &&Value| {
        id.as_str()
            .is_some_and(|id| unknown.iter().any(|u| u == id))
    };
    let rest = ids.iter().filter(|id| !is_unknown(id)).cloned().collect();
    Some((Value::Array(rest), message))
}

/// `base` with `value` at `path`, when the result is a valid config.
fn accept(base: &Value, path: &[String], value: &Value) -> Result<Value, String> {
    let node = schema_at(schema(), path).ok_or("nit has no such setting")?;
    if is_table(node) {
        return Err("this is a table of settings, not one".into());
    }
    let mut candidate = base.clone();
    set_at(&mut candidate, path, value.clone());
    if let Some(validator) = VALIDATOR.as_ref() {
        if let Some(e) = validator.iter_errors(&candidate).next() {
            return Err(e.to_string());
        }
    }
    let config = serde_json::from_value(candidate.clone()).map_err(|e| e.to_string())?;
    extra(path, value, &config)?;
    Ok(candidate)
}

// ---------- reading

/// Something wrong in the file: where, and what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// The key, dotted; empty for the file as a whole.
    pub key: String,
    pub line: Option<usize>,
    pub message: String,
}

/// The file as nit last read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub problems: Vec<Problem>,
    /// The keys written in the file, dotted, good or bad.
    pub present: BTreeSet<String>,
    /// The file didn't parse, so nit can't write it.
    pub broken: bool,
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].matches('\n').count() + 1
}

/// The line `path`'s key is on.
fn key_line(doc: &toml_edit::Document<&str>, text: &str, path: &[String]) -> Option<usize> {
    let mut table: &dyn toml_edit::TableLike = doc.as_table();
    let (last, parents) = path.split_last()?;
    for seg in parents {
        table = table.get(seg)?.as_table_like()?;
    }
    let span = table.key(last)?.span()?;
    Some(line_of(text, span.start))
}

/// Every value written in `file`, with its path; unknown keys separately.
fn leaves(
    node: &Value,
    file: &Value,
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Value)>,
    unknown: &mut Vec<Vec<String>>,
) {
    let Some(map) = file.as_object() else { return };
    for (k, v) in map {
        path.push(k.clone());
        let sub = node
            .get("properties")
            .and_then(|p| p.get(k))
            .or_else(|| node.get("additionalProperties").filter(|a| a.is_object()));
        match sub {
            Some(sub) if sub.get("properties").is_some() && v.is_object() => {
                leaves(sub, v, path, out, unknown);
            }
            Some(sub)
                if sub
                    .get("additionalProperties")
                    .is_some_and(Value::is_object)
                    && sub.get("type") == Some(&json!("object"))
                    && v.is_object() =>
            {
                leaves(sub, v, path, out, unknown);
            }
            Some(_) => out.push((path.clone(), v.clone())),
            None => unknown.push(path.clone()),
        }
        path.pop();
    }
}

/// Reads config.toml's text. A key that's wrong keeps its `last` value and is reported; the rest
/// apply, and so do the servers nit knows beside one it doesn't. A file that doesn't parse
/// changes nothing.
#[must_use]
pub fn read(text: &str, last: &Loaded) -> Loaded {
    let doc = match toml_edit::Document::parse(text) {
        Ok(doc) => doc,
        Err(e) => {
            return Loaded {
                problems: vec![Problem {
                    key: String::new(),
                    line: e.span().map(|s| line_of(text, s.start)),
                    message: e.message().to_owned(),
                }],
                broken: true,
                ..last.clone()
            }
        }
    };
    let file: Value = toml::from_str(text).unwrap_or_else(|_| json!({}));
    let (mut found, mut unknown) = (Vec::new(), Vec::new());
    leaves(schema(), &file, &mut Vec::new(), &mut found, &mut unknown);
    // Your servers first, wherever the file has them: a repository turns them on by id.
    found.sort_by_key(|(path, _)| path[0] != "language-servers");
    let last_json = serde_json::to_value(&last.config).unwrap_or_default();
    let mut config = serde_json::to_value(Config::default()).unwrap_or_default();
    let mut problems = Vec::new();
    let mut present = BTreeSet::new();
    for (path, value) in &found {
        present.insert(dotted(path));
        let mut value = value.clone();
        if let Some((known, message)) = known_servers_only(&config, path, &value) {
            value = known;
            problems.push(Problem {
                key: dotted(path),
                line: key_line(&doc, text, path),
                message,
            });
        }
        match accept(&config, path, &value) {
            Ok(next) => config = next,
            Err(message) => {
                match get_at(&last_json, path) {
                    Some(old) => set_at(&mut config, path, old.clone()),
                    None => remove_at(&mut config, path),
                }
                problems.push(Problem {
                    key: dotted(path),
                    line: key_line(&doc, text, path),
                    message,
                });
            }
        }
    }
    for path in unknown {
        problems.push(Problem {
            key: dotted(&path),
            line: key_line(&doc, text, &path),
            message: "nit has no such setting".into(),
        });
    }
    let config: Config = serde_json::from_value(config).unwrap_or_else(|_| last.config.clone());
    // Each key can be right and the server still be half of one.
    for (id, server) in &config.language_servers {
        if let Err(message) = server.declared(id) {
            let path = ["language-servers".to_owned(), id.clone()];
            problems.push(Problem {
                key: dotted(&path),
                line: key_line(&doc, text, &path),
                message,
            });
        }
    }
    Loaded {
        config,
        problems,
        present,
        broken: false,
    }
}

// ---------- the file

/// config.toml and what nit last read from it. Re-read when its size or time changes.
pub struct ConfigFile {
    path: PathBuf,
    /// The size and time last read (`None` before the first read; `Some(None)` for no file).
    state: Mutex<(Option<Stamp>, Arc<Loaded>)>,
    writing: Mutex<()>,
    /// Counts the reads that changed something, so every watcher sees each change.
    generation: std::sync::atomic::AtomicU64,
}

type Stamp = Option<(std::time::SystemTime, u64)>;

/// The header nit writes into a config.toml it creates; the first line points editors that read
/// TOML (Taplo, Even Better TOML) at the schema beside it.
const HEADER: &str = "#:schema ./config.schema.json\n# nit's settings. Settings (⌘,) writes here too; your comments and order are kept.\n";

/// The keys nit wrote itself, kept in the store, so putting one back to its default removes it.
const WRITTEN: &str = "config.written";

impl ConfigFile {
    #[must_use]
    pub fn at(path: PathBuf) -> Self {
        let file = Self {
            path,
            state: Mutex::new((None, Arc::new(Loaded::default()))),
            writing: Mutex::new(()),
            generation: std::sync::atomic::AtomicU64::new(0),
        };
        file.refresh();
        file
    }

    /// The user's config.toml.
    pub fn shared() -> &'static Self {
        static FILE: OnceLock<ConfigFile> = OnceLock::new();
        FILE.get_or_init(|| {
            // Tests never read or write your config.toml.
            if cfg!(any(test, feature = "testing")) {
                let dir = std::env::temp_dir().join(format!("nit-test-{}", std::process::id()));
                return Self::at(dir.join("config.toml"));
            }
            Self::at(user_config_path())
        })
    }

    /// Goes up each time a read changes the settings.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The settings now (a look at the file's size and time first).
    pub fn get(&self) -> Arc<Loaded> {
        self.refresh();
        Arc::clone(&lock(&self.state).1)
    }

    /// The file's text; empty when there is none. One that is there but can't be read (not
    /// UTF-8, not allowed) is an error, never empty: a save would write over it.
    fn text(&self) -> std::io::Result<String> {
        match std::fs::read_to_string(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            r => r,
        }
    }

    fn stamp(&self) -> Stamp {
        let meta = std::fs::metadata(&self.path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Reads the file again if it changed; whether it did. Problems new since the last read are
    /// logged.
    pub fn refresh(&self) -> bool {
        let stamp = self.stamp();
        let last = {
            let state = lock(&self.state);
            if state.0 == Some(stamp) {
                return false;
            }
            Arc::clone(&state.1)
        };
        let now = match self.text() {
            Ok(text) => read(&text, &last),
            Err(e) => Loaded {
                problems: vec![Problem {
                    key: String::new(),
                    line: None,
                    message: format!("can't be read: {e}"),
                }],
                broken: true,
                ..(*last).clone()
            },
        };
        for p in now.problems.iter().filter(|p| !last.problems.contains(p)) {
            term::warn(&format!("{}: {}", describe(&self.path, p), p.message));
        }
        let changed = now != *last;
        *lock(&self.state) = (Some(stamp), Arc::new(now));
        if changed {
            self.generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        changed
    }

    /// Sets `key` (dotted) to `value`; null removes it. Its default removes it too, unless you
    /// wrote it yourself: then it stays, at the default. Comments and order in the file are kept.
    ///
    /// # Errors
    /// When the key or value is wrong, or the file doesn't parse or can't be written.
    pub fn set(&self, store: &Store, key: &str, value: &Value) -> Result<(), String> {
        let _one = lock(&self.writing);
        let _all = self.lock_file()?;
        let path = undotted(key).ok_or_else(|| format!("\"{key}\" isn't a key"))?;
        let key = dotted(&path);
        let text = self
            .text()
            .map_err(|e| format!("Couldn't read {}: {e}", term::tilde(&self.path)))?;
        let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
            let line = e.span().map_or(1, |s| line_of(&text, s.start));
            format!(
                "Fix {} line {line} first: {}",
                term::tilde(&self.path),
                e.message()
            )
        })?;
        let current = serde_json::to_value(&self.get().config).unwrap_or_default();
        let default = get_at(
            &serde_json::to_value(Config::default()).unwrap_or_default(),
            &path,
        )
        .cloned();
        let mut written: BTreeSet<String> =
            serde_json::from_value(store.setting(WRITTEN)).unwrap_or_default();
        let was_there = toml_get(doc.as_table(), &path).is_some();
        if value.is_null() || Some(value) == default.as_ref() {
            if value.is_null() || written.contains(&key) || !was_there {
                toml_put(doc.as_table_mut(), &path, None)?;
                written.remove(&key);
            } else if let Some(d) = &default {
                toml_put(doc.as_table_mut(), &path, Some(to_toml(d)?))?;
            } else {
                toml_put(doc.as_table_mut(), &path, None)?;
            }
        } else {
            accept(&current, &path, value).map_err(|e| format!("{key}: {e}"))?;
            toml_put(doc.as_table_mut(), &path, Some(to_toml(value)?))?;
            if !was_there {
                written.insert(key.clone());
            }
        }
        let mut out = doc.to_string();
        if text.trim().is_empty() {
            out = format!("{HEADER}{out}");
        }
        self.write(&out)?;
        store
            .set_setting(WRITTEN, &json!(written))
            .map_err(|e| e.to_string())?;
        self.refresh();
        Ok(())
    }

    /// `config.toml.lock` beside the file, held until it is dropped: one nit at a time reads the
    /// file and writes it back, so a key another nit just saved isn't written over.
    fn lock_file(&self) -> Result<std::fs::File, String> {
        let dir = self.path.parent().ok_or("config.toml has no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file = std::fs::File::create(self.path.with_extension("toml.lock"))
            .map_err(|e| e.to_string())?;
        file.lock().map_err(|e| e.to_string())?;
        Ok(file)
    }

    /// Writes the file whole, through a temporary one of this write's own, so a reader never
    /// sees half of it; the schema goes beside it. A config.toml that is a link (kept in a
    /// dotfiles folder) stays one: the file it names is the one written.
    fn write(&self, text: &str) -> Result<(), String> {
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = self.path.parent().ok_or("config.toml has no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = file.with_extension(format!("toml.{}.{n}.tmp", std::process::id()));
        let written = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &file));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        self.write_schema();
        Ok(())
    }

    /// config.schema.json beside config.toml, for editors; rewritten only when it differs.
    pub fn write_schema(&self) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        let file = dir.join("config.schema.json");
        let text = serde_json::to_string_pretty(schema()).unwrap_or_default();
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) && dir.is_dir() {
            let _ = std::fs::write(file, text);
        }
    }

    /// Creates config.toml with its header when there's none, for opening in an editor.
    ///
    /// # Errors
    /// When it can't be written.
    pub fn ensure(&self) -> Result<(), String> {
        let _one = lock(&self.writing);
        let _all = self.lock_file()?;
        if self.path.exists() {
            return Ok(());
        }
        self.write(HEADER)
    }
}

fn describe(path: &Path, p: &Problem) -> String {
    let at = p.line.map_or_else(String::new, |l| format!(":{l}"));
    let key = if p.key.is_empty() {
        String::new()
    } else {
        format!(" {}", p.key)
    };
    format!("{}{at}{key}", term::tilde(path))
}

fn toml_get<'a>(
    table: &'a dyn toml_edit::TableLike,
    path: &[String],
) -> Option<&'a toml_edit::Item> {
    let (last, parents) = path.split_last()?;
    let mut t = table;
    for seg in parents {
        t = t.get(seg)?.as_table_like()?;
    }
    t.get(last)
}

/// Puts `item` at `path` (or removes it), making the tables on the way as implicit ones, so no
/// empty `[diff]` header appears above `[diff.hide]`.
fn toml_put(
    table: &mut dyn toml_edit::TableLike,
    path: &[String],
    item: Option<toml_edit::Item>,
) -> Result<(), String> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(());
    };
    if rest.is_empty() {
        match item {
            Some(mut item) => {
                // A value you wrote keeps its comment.
                if let (Some(toml_edit::Item::Value(old)), toml_edit::Item::Value(new)) =
                    (table.get(first), &mut item)
                {
                    *new.decor_mut() = old.decor().clone();
                }
                table.insert(first, item);
            }
            None => {
                table.remove(first);
            }
        }
        return Ok(());
    }
    if table.get(first).is_none() {
        if item.is_none() {
            return Ok(());
        }
        let mut t = toml_edit::Table::new();
        t.set_implicit(true);
        table.insert(first, toml_edit::Item::Table(t));
    }
    let child = table
        .get_mut(first)
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| {
            format!(
                "{} isn't a table in the file",
                dotted(std::slice::from_ref(first))
            )
        })?;
    let removing = item.is_none();
    toml_put(child, rest, item)?;
    // A table a removal left empty goes too, unless it carries a comment of yours.
    let emptied = table.get(first).is_some_and(|i| match i {
        toml_edit::Item::Table(t) => {
            t.is_empty()
                && !t
                    .decor()
                    .prefix()
                    .and_then(toml_edit::RawString::as_str)
                    .is_some_and(|p| p.contains('#'))
        }
        _ => false,
    });
    if removing && emptied {
        table.remove(first);
    }
    Ok(())
}

fn to_toml(v: &Value) -> Result<toml_edit::Item, String> {
    fn value(v: &Value) -> Result<toml_edit::Value, String> {
        Ok(match v {
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                (Some(i), _) => i.into(),
                (None, Some(f)) => f.into(),
                _ => return Err("a number TOML can't hold".into()),
            },
            Value::String(s) => s.as_str().into(),
            Value::Array(items) => {
                let mut a = toml_edit::Array::new();
                for i in items {
                    a.push(value(i)?);
                }
                toml_edit::Value::Array(a)
            }
            _ => return Err("not a value config.toml can hold".into()),
        })
    }
    value(v).map(toml_edit::Item::Value)
}

// ---------- the page's list

/// Every setting for the page, in the schema's order: its key, group, kind, allowed values,
/// default, description, value, whether it's changed, where it's from, and its problem. The keys
/// and this repository's table are listed by what's in them.
#[must_use]
pub fn entries(loaded: &Loaded, repo: Option<&str>) -> Vec<Value> {
    let schema = schema();
    let mut paths = Vec::new();
    fixed_leaves(schema, &mut Vec::new(), &mut paths);
    for action in loaded.config.keys.keys() {
        paths.push(vec!["keys".into(), action.clone()]);
    }
    if let Some(repo) = repo {
        paths.push(vec!["repo".into(), repo.into(), "language-servers".into()]);
    }
    let value = serde_json::to_value(&loaded.config).unwrap_or_default();
    let defaults = serde_json::to_value(Config::default()).unwrap_or_default();
    paths
        .iter()
        .map(|path| {
            let node = schema_at(schema, path).cloned().unwrap_or_default();
            let key = dotted(path);
            let default = get_at(&defaults, path).cloned().unwrap_or_else(|| {
                if node.get("type") == Some(&json!("array")) {
                    json!([])
                } else {
                    Value::Null
                }
            });
            let now = get_at(&value, path)
                .cloned()
                .unwrap_or_else(|| default.clone());
            let kind = if node.get("enum").is_some() {
                "enum"
            } else {
                node.get("type").and_then(Value::as_str).unwrap_or("string")
            };
            let mut e = Map::new();
            e.insert("key".into(), key.clone().into());
            e.insert("group".into(), path[0].clone().into());
            e.insert("type".into(), kind.into());
            if let Some(values) = node.get("enum") {
                e.insert("values".into(), values.clone());
            }
            for bound in ["minimum", "maximum", "maxLength"] {
                if let Some(b) = node.get(bound) {
                    e.insert(bound.into(), b.clone());
                }
            }
            e.insert("default".into(), default.clone());
            // A map's entry (an action's keys) has its map's description.
            let doc = node.get("description").cloned().or_else(|| {
                schema_at(schema, &path[..path.len() - 1])?
                    .get("description")
                    .cloned()
            });
            // A doc comment's line breaks are wrapping, not meaning: one line for a tooltip.
            let doc = doc
                .as_ref()
                .and_then(Value::as_str)
                .map(|d| Value::from(d.split_whitespace().collect::<Vec<_>>().join(" ")));
            e.insert("doc".into(), doc.unwrap_or_default());
            e.insert("changed".into(), (now != default).into());
            e.insert("value".into(), now);
            let from = if loaded.present.contains(&key) {
                "user"
            } else {
                "default"
            };
            e.insert("from".into(), from.into());
            if let Some(p) = loaded.problems.iter().find(|p| p.key == key) {
                e.insert("error".into(), p.message.clone().into());
            }
            Value::Object(e)
        })
        .collect()
}

/// One key's entry, as the list has it.
#[must_use]
pub fn entry(file: &ConfigFile, repo: Option<&str>, key: &str) -> Option<Value> {
    let key = dotted(&undotted(key)?);
    entries(&file.get(), repo)
        .into_iter()
        .find(|e| e["key"] == key.as_str())
}

/// GET /api/config's body.
#[must_use]
pub fn listing(file: &ConfigFile, repo: Option<&str>) -> Value {
    let loaded = file.get();
    json!({
        "file": term::tilde(file.path()),
        "problems": loaded.problems,
        "entries": entries(&loaded, repo),
    })
}

// ---------- the page's older shapes, read from and written to the config

/// Each field of the page's `Prefs` and the key it is.
const PREFS: &[(&str, &str)] = &[
    ("fontSize", "appearance.code-size"),
    ("wrap", "appearance.wrap"),
    ("indicators", "diff.line-markers"),
    ("inlineChanges", "diff.inline-changes"),
    ("model", "ai.claude.model"),
    ("effort", "ai.claude.effort"),
    ("nits", "ai.nits"),
    ("auth", "ai.claude.sign-in"),
    ("hideGenerated", "diff.hide.generated"),
    ("hideTests", "diff.hide.tests"),
    ("hideDocs", "diff.hide.docs"),
    ("hideViewed", "diff.hide.viewed"),
    ("hideWhitespace", "diff.hide.whitespace"),
    ("hideLayout", "diff.hide.line-breaks"),
    ("hideTrailingCommas", "diff.hide.trailing-commas"),
    ("hideImportOrder", "diff.hide.import-order"),
    ("guided", "diff.guide-order"),
    ("reviewer", "ai.reviewer"),
    ("nitProvider", "ai.nit.provider"),
    ("nitModel", "ai.nit.model"),
    ("nitUrl", "ai.nit.url"),
    ("nitEffort", "ai.nit.effort"),
    ("codexAuth", "ai.codex.sign-in"),
    ("codexModel", "ai.codex.model"),
    ("codexEffort", "ai.codex.effort"),
    ("acpAgent", "ai.acp.agent"),
    ("acpCommand", "ai.acp.command"),
    ("acpModel", "ai.acp.model"),
    ("acpEffort", "ai.acp.effort"),
    ("pollSeconds", "github.poll-seconds"),
    ("syncViewed", "github.sync-viewed"),
];

/// Values the page spells differently, per field: (page, file).
fn spellings(field: &str) -> &'static [(&'static str, &'static str)] {
    match field {
        "inlineChanges" => &[("word", "words"), ("char", "chars"), ("none", "off")],
        "auth" | "codexAuth" => &[("login", "account"), ("apiKey", "api-key")],
        _ => &[],
    }
}

fn respell(field: &str, v: &Value, to_file: bool) -> Value {
    let Some(s) = v.as_str() else {
        return v.clone();
    };
    spellings(field)
        .iter()
        .find(|(page, file)| s == if to_file { *page } else { *file })
        .map_or_else(
            || v.clone(),
            |(page, file)| Value::from(if to_file { *file } else { *page }),
        )
}

/// The page's `Prefs`, from the config.
#[must_use]
pub fn prefs(config: &Config) -> crate::types::Prefs {
    let c = serde_json::to_value(config).unwrap_or_default();
    let mut out = match serde_json::to_value(crate::types::Prefs::default()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for (field, key) in PREFS {
        if let Some(v) = undotted(key).and_then(|p| get_at(&c, &p).cloned()) {
            out.insert((*field).to_owned(), respell(field, &v, false));
        }
    }
    serde_json::from_value(Value::Object(out)).unwrap_or_default()
}

/// The page's prefs patch as config keys and values; unknown fields are dropped.
#[must_use]
pub fn prefs_patch(patch: &Value) -> Vec<(&'static str, Value)> {
    PREFS
        .iter()
        .filter_map(|(field, key)| {
            let v = patch.get(*field)?;
            // The page's model field is trimmed.
            let v = match v.as_str() {
                Some(s) if matches!(*field, "codexModel" | "acpAgent" | "acpCommand") => {
                    Value::from(s.trim())
                }
                _ => respell(field, v, true),
            };
            Some((*key, v))
        })
        .collect()
}

/// The saved theme (which carries the theme's computed colours, a cache) with the mode and names
/// from the config.
#[must_use]
pub fn theme(saved: Value, config: &Config) -> Value {
    let mut t = if saved.is_object() { saved } else { json!({}) };
    let a = &config.appearance;
    t["mode"] = serde_json::to_value(a.theme).unwrap_or_default();
    t["lightThemeName"] = a.light_theme.clone().into();
    t["darkThemeName"] = a.dark_theme.clone().into();
    t
}

/// The theme's settings in a saved theme, as config keys.
#[must_use]
pub fn theme_patch(theme: &Value) -> Vec<(&'static str, Value)> {
    [
        ("mode", "appearance.theme"),
        ("lightThemeName", "appearance.light-theme"),
        ("darkThemeName", "appearance.dark-theme"),
    ]
    .into_iter()
    .filter_map(|(field, key)| Some((key, theme.get(field).filter(|v| v.is_string())?.clone())))
    .collect()
}

/// The saved layout with its diff style from the config.
#[must_use]
pub fn layout(saved: Value, config: &Config) -> Value {
    let mut l = if saved.is_object() { saved } else { json!({}) };
    l["style"] = serde_json::to_value(config.diff.layout).unwrap_or_default();
    l
}

/// Writes `pairs` into the config, one key at a time; a value that's unchanged isn't written.
///
/// # Errors
/// The first key that can't be written, and why.
pub fn set_all(file: &ConfigFile, store: &Store, pairs: &[(&str, Value)]) -> Result<(), String> {
    let now = serde_json::to_value(&file.get().config).unwrap_or_default();
    // All or nothing: every value is checked before any is written.
    let mut candidate = now.clone();
    for (key, v) in pairs.iter().filter(|(_, v)| !v.is_null()) {
        let path = undotted(key).ok_or_else(|| format!("\"{key}\" isn't a key"))?;
        candidate = accept(&candidate, &path, v).map_err(|e| format!("{key}: {e}"))?;
    }
    for (key, v) in pairs {
        let same = undotted(key)
            .and_then(|p| get_at(&now, &p).cloned())
            .as_ref()
            == Some(v);
        if !same {
            file.set(store, key, v)?;
        }
    }
    Ok(())
}

// ---------- moving the database's settings into the file, once

const MIGRATED: &str = "config.migrated";

/// Moves settings from nit's database into config.toml the first time this nit runs: each one
/// that isn't the default and that the file doesn't already set. The rows stay as a backup, and
/// a move that failed is tried again next time.
pub fn migrate(file: &ConfigFile, store: &Store) {
    if store.setting(MIGRATED) == json!(true) {
        return;
    }
    let present = file.get().present.clone();
    let mut pairs = prefs_patch(&store.setting("prefs"));
    pairs.extend(theme_patch(&store.setting("theme")));
    if let Some(style) = store
        .setting("layout")
        .get("style")
        .filter(|s| s.is_string())
    {
        pairs.push(("diff.layout", style.clone()));
    }
    let defaults = serde_json::to_value(Config::default()).unwrap_or_default();
    let mut moved = true;
    for (key, v) in pairs {
        let Some(path) = undotted(key) else { continue };
        if present.contains(key) || get_at(&defaults, &path) == Some(&v) {
            continue;
        }
        if let Err(e) = file.set(store, key, &v) {
            term::warn(&format!("couldn't move {key} into config.toml: {e}"));
            moved = false;
        }
    }
    if moved {
        let _ = store.set_setting(MIGRATED, &json!(true));
    }
}

/// Moves one repository's language servers from the database into `[repo."…"]`, once.
pub fn migrate_repo(file: &ConfigFile, store: &Store, row: &str, repo: &str) {
    let done = format!("{MIGRATED}.{row}");
    if store.setting(&done) == json!(true) {
        return;
    }
    let on: Vec<String> = serde_json::from_value(store.setting(row)).unwrap_or_default();
    let key = dotted(&["repo".into(), repo.into(), "language-servers".into()]);
    if !on.is_empty() && !file.get().present.contains(&key) {
        if let Err(e) = file.set(store, &key, &json!(on)) {
            term::warn(&format!("couldn't move {key} into config.toml: {e}"));
            return;
        }
    }
    let _ = store.set_setting(&done, &json!(true));
}

#[cfg(test)]
mod tests;
