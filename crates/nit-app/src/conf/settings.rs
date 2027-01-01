//! Every setting nit has, as the types config.toml is read into. A setting is defined here and
//! nowhere else: the schema, the checks and the page's list all come from these types.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::types::KeyProvider;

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
        #[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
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
    /// The colours of added, removed and warnings: for one who can't tell red from green, or blue from yellow.
    ColorVision {
        Standard,
        RedGreen,
        BlueYellow
    }
);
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
choice!(
    /// What an account runs: Claude Code or Codex on a login or key of its own, or nit's own
    /// engine on an API key (`nit`), with nothing to install.
    AccountAgent { Claude, Codex, Nit }
);
choice!(SignIn { Account, ApiKey });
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
    pub security: Security,
    /// Your keys for the page's actions, by action id, in nit's notation: "c", "C" for ⇧C,
    /// "Mod+j" (⌘ on a Mac, Ctrl elsewhere), "g d" for one key after another.
    pub keys: BTreeMap<String, Vec<String>>,
    /// Language servers of your own, by an id you choose.
    pub language_servers: BTreeMap<String, LanguageServer>,
    /// Which servers serve a language, by nit's id for it (`typescript`, `rust`). Only your
    /// config.toml chooses them, never a repository's files.
    pub languages: BTreeMap<String, Language>,
    /// Your plugins, by the name of their folder in `plugins` beside this file.
    pub plugins: BTreeMap<String, Plugin>,
    /// Logins nit may run an agent under, by a name you choose. A repository picks one with
    /// `[repo."…".ai] account = "<name>"`.
    pub accounts: BTreeMap<String, Account>,
    /// Per repository, by its origin (host/owner/name), its organization (host/owner), or its
    /// folder path (`~/work`). See [`Config::ai_for`] for how keys are chosen.
    pub repo: BTreeMap<String, Repo>,
}

/// Which repository a review belongs to: its origin (`host/owner/name`, lowercase) when it has
/// one, and its main worktree folder (never a linked worktree).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoScope {
    pub origin: Option<String>,
    pub main: PathBuf,
    /// What was picked to run AI in this one review, over every saved choice.
    pub pick: Option<RepoAi>,
}

fn is_dir_key(key: &str) -> bool {
    key.starts_with('/') || key == "~" || key.starts_with("~/")
}

fn expanded(key: &str) -> PathBuf {
    if key == "~" {
        crate::store::home()
    } else if let Some(rest) = key.strip_prefix("~/") {
        crate::store::home().join(rest)
    } else {
        PathBuf::from(key)
    }
}

/// Whether `key` can name a scope in `[repo."…"]`: a folder that is there, or a repository or
/// organization with its host.
///
/// # Errors
/// What is wrong with it, in words for the page.
pub fn check_scope(key: &str) -> Result<(), String> {
    if is_dir_key(key) {
        return if expanded(key).is_dir() {
            Ok(())
        } else {
            Err(format!("There is no folder {key} on this machine."))
        };
    }
    let parts: Vec<&str> = key.split('/').collect();
    let is_named = parts
        .iter()
        .all(|p| !p.is_empty() && !p.contains(char::is_whitespace));
    // Two names with no host would be `owner/name`, which matches nothing.
    if is_named && (parts.len() > 2 || (parts.len() == 2 && parts[0].contains('.'))) {
        return Ok(());
    }
    Err(format!(
        "\"{key}\" isn't a repository (github.com/acme/shop), an organization (github.com/acme) or a folder (~/work)."
    ))
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
#[allow(clippy::struct_excessive_bools)]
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
    /// The code font, by family name; empty is nit's mono stack.
    pub code_font: String,
    /// Wrap long lines.
    pub wrap: bool,
    /// Open a review in focus mode: the code alone.
    pub focus: bool,
    /// Added, removed and warnings in colours you can tell apart, in any theme.
    pub color_vision: ColorVision,
    /// Nothing slides, fades or spins. Always so when your system asks for it.
    pub reduce_motion: bool,
    /// nit's icon in the menu bar while its server runs, on a Mac.
    pub menu_bar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Mode::System,
            light_theme: "zinc-light".into(),
            dark_theme: "zinc-dark".into(),
            code_size: 12.5,
            code_font: String::new(),
            wrap: false,
            focus: false,
            color_vision: ColorVision::Standard,
            reduce_motion: false,
            menu_bar: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Diff {
    /// Side by side, or one column.
    pub layout: Layout,
    /// What a changed line highlights: syntax-aware changes, words, characters, or nothing.
    pub inline_changes: Inline,
    /// How changed lines are marked in the gutter.
    pub line_markers: Markers,
    /// The minimap beside a diff: the whole file, with its changes and comments marked. Without it,
    /// the diff has a scrollbar.
    pub minimap: bool,
    /// Keep the function or class you're in at the top as you scroll.
    pub sticky_scroll: bool,
    /// Each line of a diff says who last changed it and when, after its code.
    pub blame: bool,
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
            minimap: true,
            sticky_scroll: true,
            blame: false,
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
#[allow(clippy::struct_excessive_bools)]
pub struct Ai {
    /// Which agent reviews.
    pub reviewer: Reviewer,
    /// The `[accounts]` entry that runs AI everywhere, over `reviewer`; empty is none. A
    /// `[repo."…".ai]` that names a reviewer or an account goes over it.
    #[schemars(length(max = 100))]
    pub account: String,
    /// Nitpicks in co-review.
    pub nits: bool,
    /// When an agent asks for a dependency's source that this machine hasn't installed, clone
    /// the package's repository at that version into nit's own folder.
    pub fetch_sources: bool,
    /// When an agent's tools ask about a file, start the language server installed for it, for
    /// that review only, if it runs nothing of the branch's own (no build files) and isn't one
    /// you added.
    pub start_language_servers: bool,
    /// Code mode: agents may run a program over nit's tools that read (`execute`), so a question
    /// that takes many calls is one, and only what the program returns reaches their context.
    pub code_mode: bool,
    pub nit: Nit,
    pub claude: Claude,
    pub codex: Codex,
    pub acp: Acp,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            reviewer: Reviewer::Auto,
            account: String::new(),
            nits: true,
            fetch_sources: true,
            start_language_servers: true,
            code_mode: true,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Claude {
    /// Your Claude account, or an API key kept in the keychain.
    pub sign_in: SignIn,
    /// The model, by the name Claude Code lists it under; default is Claude Code's own.
    #[schemars(length(max = 200))]
    pub model: String,
    /// How hard it thinks; default is Claude Code's own.
    pub effort: ClaudeEffort,
}

impl Default for Claude {
    fn default() -> Self {
        Self {
            sign_in: SignIn::default(),
            model: "default".to_owned(),
            effort: ClaudeEffort::default(),
        }
    }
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

choice!(
    /// The least severe security finding shown.
    SecuritySeverity {
        Low,
        Medium,
        High,
        Critical
    }
);
choice!(
    /// What Trivy looks for.
    TrivyScanner {
        Vuln,
        Secret,
        Misconfig,
        License
    }
);

impl TrivyScanner {
    /// The scanner as Trivy's `--scanners` names it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Vuln => "vuln",
            Self::Secret => "secret",
            Self::Misconfig => "misconfig",
            Self::License => "license",
        }
    }
}

impl From<SecuritySeverity> for crate::types::SecurityLevel {
    fn from(severity: SecuritySeverity) -> Self {
        match severity {
            SecuritySeverity::Critical => Self::Critical,
            SecuritySeverity::High => Self::High,
            SecuritySeverity::Medium => Self::Medium,
            SecuritySeverity::Low => Self::Low,
        }
    }
}

/// Security scanners: each one nit knows that is on your PATH scans every review, and what they
/// find shows on the changed lines. A scanner nit doesn't know comes from a plugin of yours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Security {
    /// The least severe finding shown, from any scanner.
    pub severity: SecuritySeverity,
    /// Show findings in files the change doesn't touch too.
    pub everything: bool,
    /// On a review with a pull request, show GitHub's Dependabot and code scanning alerts for the
    /// changed files.
    pub github: bool,
    pub trivy: Trivy,
    pub semgrep: Scanner,
    pub osv_scanner: Scanner,
    pub gitleaks: Scanner,
    pub grype: Scanner,
    pub snyk: Scanner,
}

impl Default for Security {
    fn default() -> Self {
        Self {
            severity: SecuritySeverity::Low,
            everything: false,
            github: true,
            trivy: Trivy::default(),
            semgrep: Scanner::default(),
            osv_scanner: Scanner::default(),
            gitleaks: Scanner::default(),
            grype: Scanner::default(),
            snyk: Scanner::default(),
        }
    }
}

impl Security {
    /// Options a bundled scanner plugin reads, for the settings that drive it.
    #[must_use]
    pub fn core_options(&self, name: &str) -> Option<Map<String, Value>> {
        if name != "trivy" {
            return None;
        }
        let severity = serde_json::to_value(self.severity).ok()?;
        let scanners: Vec<&str> = self.trivy.scanners.iter().map(|s| s.name()).collect();
        let mut options = Map::new();
        options.insert("severity".into(), severity);
        options.insert("scanners".into(), serde_json::json!(scanners));
        Some(options)
    }

    /// Whether the scanner nit knows as `id` (its key here) is on; one nit doesn't know is.
    #[must_use]
    pub fn on(&self, id: &str) -> bool {
        match id {
            "trivy" => self.trivy.on,
            "semgrep" => self.semgrep.on,
            "osv-scanner" => self.osv_scanner.on,
            "gitleaks" => self.gitleaks.on,
            "grype" => self.grype.on,
            "snyk" => self.snyk.on,
            "github" => self.github,
            _ => true,
        }
    }
}

/// One of your plugins: `plugins/<name>/plugin.lua` beside config.toml.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Plugin {
    /// Offer its commands and run its scanners. Off, Settings still lists it.
    pub on: bool,
    /// Values for the options the plugin declares with `nit.options`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map<String, Value>,
}

impl Default for Plugin {
    fn default() -> Self {
        Self {
            on: true,
            options: Map::new(),
        }
    }
}

/// A scanner nit knows: it scans each review when it's on your PATH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Scanner {
    /// Scan each review when it's installed.
    pub on: bool,
}

impl Default for Scanner {
    fn default() -> Self {
        Self { on: true }
    }
}

/// Trivy: it reads the repository's own `trivy.yaml` and `.trivyignore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Trivy {
    /// Scan each review when Trivy is installed.
    pub on: bool,
    /// What to look for: known vulnerabilities in dependencies, secrets, misconfigurations,
    /// licenses.
    pub scanners: Vec<TrivyScanner>,
}

impl Default for Trivy {
    fn default() -> Self {
        Self {
            on: true,
            scanners: vec![
                TrivyScanner::Vuln,
                TrivyScanner::Secret,
                TrivyScanner::Misconfig,
            ],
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
    /// The language servers turned on for this repository, whatever their language's default.
    pub language_servers: Vec<String>,
    /// The language servers turned off for this repository, over their language's `on` in
    /// `[languages]`.
    pub language_servers_off: Vec<String>,
    /// AI choices that override [`Config::ai`] for this repository; see [`RepoAi`].
    #[serde(default, skip_serializing_if = "RepoAi::is_empty")]
    pub ai: RepoAi,
}

/// The `[ai]` choices one repository overrides, under `[repo."…".ai]`. Every field is an
/// override: a field left out uses the value in `[ai]`, and an override that sets nothing takes
/// part in no rule (see [`Config::ai_for`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case", default)]
pub struct RepoAi {
    /// Which agent reviews, over `ai.reviewer`.
    pub reviewer: Option<Reviewer>,
    /// Claude Code's choices, over `[ai.claude]`.
    pub claude: Option<RepoClaude>,
    /// Codex's choices, over `[ai.codex]`.
    pub codex: Option<RepoCodex>,
    /// nit's own engine's choices, over `[ai.nit]`.
    pub nit: Option<RepoNit>,
    /// Another ACP agent's choices, over `[ai.acp]`.
    pub acp: Option<RepoAcp>,
    /// Which `[accounts]` entry reviews this repository, over `ai.reviewer`. Its agent is the
    /// reviewer, and its folder is that agent's login.
    pub account: Option<String>,
}

impl RepoAi {
    /// Whether nothing here overrides anything: every field and every per-reviewer table is unset.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reviewer.is_none()
            && self.claude.as_ref().is_none_or(RepoClaude::is_empty)
            && self.codex.as_ref().is_none_or(RepoCodex::is_empty)
            && self.nit.as_ref().is_none_or(RepoNit::is_empty)
            && self.acp.as_ref().is_none_or(RepoAcp::is_empty)
            && self.account.is_none()
    }
}

/// `[ai.claude]` overrides for a repository; each field is optional and over the same one in
/// `[ai.claude]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case", default)]
pub struct RepoClaude {
    /// How Claude signs in, over `ai.claude.sign-in`.
    pub sign_in: Option<SignIn>,
    /// The model, over `ai.claude.model`.
    pub model: Option<String>,
    /// How hard it thinks, over `ai.claude.effort`.
    pub effort: Option<ClaudeEffort>,
}

impl RepoClaude {
    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sign_in.is_none() && self.model.is_none() && self.effort.is_none()
    }
}

/// `[ai.codex]` overrides for a repository; each field is optional and over the same one in
/// `[ai.codex]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case", default)]
pub struct RepoCodex {
    /// How Codex signs in, over `ai.codex.sign-in`.
    pub sign_in: Option<SignIn>,
    /// The model, over `ai.codex.model`.
    pub model: Option<String>,
    /// How hard it thinks, over `ai.codex.effort`.
    pub effort: Option<CodexEffort>,
}

impl RepoCodex {
    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sign_in.is_none() && self.model.is_none() && self.effort.is_none()
    }
}

/// `[ai.nit]` overrides for a repository; each field is optional and over the same one in
/// `[ai.nit]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case", default)]
pub struct RepoNit {
    /// Whose API nit's engine calls, over `ai.nit.provider`.
    pub provider: Option<Provider>,
    /// The model, over `ai.nit.model`.
    pub model: Option<String>,
    /// The model server's address, over `ai.nit.url`.
    pub url: Option<String>,
    /// How hard it thinks, over `ai.nit.effort`.
    pub effort: Option<ClaudeEffort>,
}

impl RepoNit {
    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.provider.is_none()
            && self.model.is_none()
            && self.url.is_none()
            && self.effort.is_none()
    }
}

/// `[ai.acp]` overrides for a repository; each field is optional and over the same one in
/// `[ai.acp]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case", default)]
pub struct RepoAcp {
    /// The agent by name, over `ai.acp.agent`.
    pub agent: Option<String>,
    /// The command that starts it, over `ai.acp.command`.
    pub command: Option<String>,
    /// Its model, over `ai.acp.model`.
    pub model: Option<String>,
    /// How hard it thinks, over `ai.acp.effort`.
    pub effort: Option<String>,
}

impl RepoAcp {
    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.agent.is_none()
            && self.command.is_none()
            && self.model.is_none()
            && self.effort.is_none()
    }
}

/// One login or API key that runs AI, by name. `folder` is where that agent keeps its sign-in when it isn't
/// the default (`~/.claude` or `~/.codex`): nit sets `CLAUDE_CONFIG_DIR` or `CODEX_HOME` to it for
/// every review that names this account. Empty is the agent's default login.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Account {
    /// Which agent the login is for.
    pub agent: AccountAgent,
    /// For the agent `nit`: whose API its key is for. `auto` is Anthropic.
    pub provider: Provider,
    /// For the provider `compatible`: the address of a server that speaks `OpenAI`'s chat API, up
    /// to its version (`http://localhost:11434/v1`).
    #[schemars(length(max = 300), regex(pattern = r"^(https?://\S+)?$"))]
    pub url: String,
    /// The model it runs, as its agent or provider names it. Empty is the agent's setting under
    /// `[ai]`, and for `nit` the provider's default.
    #[schemars(length(max = 200))]
    pub model: String,
    /// The folder the agent's login is kept in, by full path or `~`; empty is its default.
    #[schemars(length(max = 500))]
    pub folder: String,
    /// The agent's own login in `folder`, or an API key of this account's own, kept in your keychain.
    pub sign_in: SignIn,
    /// Who nit signed this account in as, by the agent's own words (an email or an account name).
    /// A review that finds the folder signed into someone else is blocked, so it never reaches the
    /// wrong account.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 300))]
    pub signed_in_as: Option<String>,
}

impl Account {
    /// Whose API the key of a `nit` account is for.
    #[must_use]
    pub fn key_provider(&self) -> KeyProvider {
        Option::from(self.provider).unwrap_or(KeyProvider::Anthropic)
    }
}

/// The servers you chose for one language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", default)]
pub struct Language {
    /// The server that answers definitions, references, hover and callers: one nit knows for
    /// the language (`tsrs`) or one of your `[language-servers]`. Empty is nit's choice.
    pub server: String,
    /// Your `[language-servers]` that check its files beside the server: their problems show
    /// with the server's. They answer nothing else.
    pub linters: Vec<String>,
    /// Its server starts in every repository without being turned on there, unless the
    /// repository turns it off (`[repo."…"] language-servers-off`). It starts only where it runs
    /// none of the branch's own code; a repository that turns it on starts it regardless.
    pub on: bool,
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
    /// Whether your plugin `name` is on: every plugin is, unless you turned it off.
    #[must_use]
    pub fn plugin_on(&self, name: &str) -> bool {
        self.plugins.get(name).is_none_or(|p| p.on)
    }

    /// The language servers you declared, without those `read` reports as wrong.
    #[must_use]
    pub fn declared_servers(&self) -> Vec<nit_lsp::Declared> {
        let declared = self.language_servers.iter();
        declared.filter_map(|(id, s)| s.declared(id).ok()).collect()
    }

    /// The servers on by default in every repository (`[languages.<id>] on`), by the id each
    /// runs as: the language's own (`rust`), or yours when it is the one chosen for it.
    #[must_use]
    pub fn default_servers(&self) -> Vec<String> {
        self.languages
            .iter()
            .filter(|(_, l)| l.on)
            .map(|(id, l)| {
                if self.language_servers.contains_key(&l.server) {
                    l.server.clone()
                } else {
                    id.clone()
                }
            })
            .collect()
    }

    /// What repository `repo` chose for `server`: on, off, or `None` for its language's default.
    #[must_use]
    pub fn repo_server(&self, repo: &str, server: &str) -> Option<bool> {
        let entry = self.repo.get(repo)?;
        if entry.language_servers.iter().any(|s| s == server) {
            Some(true)
        } else if entry.language_servers_off.iter().any(|s| s == server) {
            Some(false)
        } else {
            None
        }
    }

    /// The AI override for `scope`: what was picked for that one review, else the one set in
    /// `[repo."…".ai]`, if any. Keys match an exact origin
    /// (`github.com/acme/shop`), an organization (`github.com/acme`, the origin's host/owner), or
    /// a folder (`~/work` or an absolute path), which matches the main worktree and anything
    /// inside it. An exact origin beats the deepest matching folder, which beats the
    /// organization; entries whose `ai` sets nothing take part in no rule, so a lower one can win.
    #[must_use]
    pub fn ai_for<'a>(&'a self, scope: &'a RepoScope) -> Option<&'a RepoAi> {
        let picked = scope.pick.as_ref().filter(|ai| !ai.is_empty());
        if picked.is_some() {
            return picked;
        }
        let origin = scope.origin.as_deref().map(str::to_lowercase);
        if let Some(origin) = origin.as_deref() {
            let exact = self.repo.iter().find_map(|(key, entry)| {
                (!is_dir_key(key) && key.eq_ignore_ascii_case(origin) && !entry.ai.is_empty())
                    .then_some(&entry.ai)
            });
            if exact.is_some() {
                return exact;
            }
        }
        let main = canonical(&scope.main);
        let folder = self
            .repo
            .iter()
            .filter_map(|(key, entry)| {
                if !is_dir_key(key) || entry.ai.is_empty() {
                    return None;
                }
                let dir = canonical(&expanded(key));
                main.starts_with(&dir)
                    .then(|| (dir.components().count(), &entry.ai))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, ai)| ai);
        if folder.is_some() {
            return folder;
        }
        origin.as_deref().and_then(|origin| {
            let organization = origin.rsplit_once('/').map(|(org, _)| org)?;
            self.repo.iter().find_map(|(key, entry)| {
                (!is_dir_key(key) && key.eq_ignore_ascii_case(organization) && !entry.ai.is_empty())
                    .then_some(&entry.ai)
            })
        })
    }

    /// The account AI runs on for `scope`: the one its override names, else the one for
    /// everywhere (`ai.account`) unless that override names a reviewer. `None` when none is named.
    ///
    /// # Errors
    /// It names one there is none of: AI stays off, as any other login could be the wrong one.
    pub fn account<'a>(
        &'a self,
        scope: Option<&'a RepoScope>,
    ) -> Result<Option<(&'a str, &'a Account)>, String> {
        let name = match scope.and_then(|scope| self.ai_for(scope)) {
            Some(ai) if ai.account.is_some() => ai.account.as_deref(),
            Some(ai) if ai.reviewer.is_some() => None,
            _ => Some(self.ai.account.as_str()),
        };
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(None);
        };
        let account = self.accounts.get(name).ok_or_else(|| {
            format!("AI is set to the account \"{name}\", and nit has no account of that name. Add it in Settings → AI & MCP, or pick another.")
        })?;
        Ok(Some((name, account)))
    }
}

impl LanguageServer {
    /// The server as nit runs it, or why it can't.
    ///
    /// # Errors
    /// Why the table doesn't make a server nit can run.
    pub fn declared(&self, id: &str) -> Result<nit_lsp::Declared, String> {
        nit_lsp::Declared::new(
            id,
            &self.name,
            &self.command,
            &self.extensions,
            &self.initialization_options,
        )
    }
}
