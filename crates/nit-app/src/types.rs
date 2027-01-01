//! The page's wire shapes that more than one part of the server uses. The page's TypeScript for
//! them, `web/shared/server/wire.ts`, is written from these by the test in `types/wire.rs`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::conf::settings::{Provider, Reviewer, SignIn};

#[cfg(any(test, feature = "testing"))]
pub mod wire;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Additions,
    Deletions,
}

/// What a finding is about: what the change does, or how it is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FindingKind {
    Behaviour,
    Structure,
}

/// Why Claude proposed a comment: what it checked, and the rule it relies on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Proposal {
    pub verdict: Verdict,
    pub severity: Severity,
    /// The input or state that makes it fail.
    pub trigger: Option<String>,
    /// `file:line` places read to support it.
    pub evidence: Vec<String>,
    /// The project guideline it cites, quoted from the base branch.
    pub guideline: Option<GuidelineQuote>,
    /// `structure` for how the change is built (duplication, a function doing two jobs, a
    /// needless abstraction); none for what it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(type = "\"structure\""))]
    pub kind: Option<FindingKind>,
    /// The reviewer dismissed it. It is kept, folded where it was, as a resolved thread is on
    /// GitHub: never posted, and there to come back to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dismissed: bool,
    /// Why the reviewer dismissed it, when they said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub reason: Option<DismissReason>,
}

/// Why the reviewer dismissed a finding. Only `Wrong` says co-review was mistaken; `Handled`
/// says nothing about it at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum DismissReason {
    /// It isn't so: the code doesn't fail the way it says.
    Wrong,
    /// It may be so, but it isn't worth raising.
    Noise,
    /// It is so, and it is taken care of already, elsewhere or later.
    Handled,
}

impl DismissReason {
    /// As the wire and the store spell it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::Noise => "noise",
            Self::Handled => "handled",
        }
    }

    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        [Self::Wrong, Self::Noise, Self::Handled]
            .into_iter()
            .find(|r| r.word() == word)
    }
}

impl Proposal {
    /// A proposal with nothing behind it yet but how sure and how important it is.
    #[must_use]
    pub fn new(verdict: Verdict, severity: Severity) -> Self {
        Self {
            verdict,
            severity,
            trigger: None,
            evidence: Vec::new(),
            guideline: None,
            kind: None,
            dismissed: false,
            reason: None,
        }
    }
}

/// `CONFIRMED`: the evidence was read. `PLAUSIBLE`: one unverified assumption, asked as a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    Confirmed,
    Plausible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Important,
    Nit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct GuidelineQuote {
    pub file: String,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
    pub body: String,
    /// Replacement text for lines start..end on the additions side.
    pub suggestion: Option<String>,
    /// The commented lines' text when the draft was written, to re-anchor it later.
    pub anchor: Vec<String>,
    /// A reply to an existing GitHub review thread (its id), posted with the review.
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Set while this is Claude's proposal: never posted or applied until accepted.
    #[serde(default)]
    pub proposal: Option<Proposal>,
    /// The thread with your coding agent under it, oldest first: its answers and yours. nit
    /// writes it, never the page.
    #[serde(default)]
    pub replies: Vec<Reply>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// One message under a comment, between you and your coding agent (`nit mcp`'s `reply`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[cfg_attr(any(test, feature = "testing"), ts(type = "\"agent\" | \"you\""))]
    pub from: String,
    pub body: String,
    pub at: i64,
    /// The agent's: the files it changed since its last answer, and the snapshots around them,
    /// for what changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ChangedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub before: Option<String>,
    /// Set when what it changed was kept, for `/api/drafts/{id}/changes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub after: Option<String>,
}

impl Draft {
    /// The reviewer's own comment on the lines `at`: no suggestion, no thread, nothing it was
    /// proposed from.
    #[must_use]
    pub fn written(at: Place, body: String) -> Self {
        let now = now_ms();
        Self {
            replies: Vec::new(),
            id: crate::id::new_id(),
            path: at.path,
            side: at.side,
            start: at.start,
            end: at.end,
            body,
            suggestion: None,
            anchor: Vec::new(),
            reply_to: None,
            proposal: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// A comment proposed on the lines `at`, which read `anchor`, waiting for the reviewer to
    /// accept it; with no suggestion until one is set.
    #[must_use]
    pub fn proposed(at: Place, anchor: Vec<String>, body: String, proposal: Proposal) -> Self {
        Self {
            anchor,
            proposal: Some(proposal),
            ..Self::written(at, body)
        }
    }

    /// Waiting on your coding agent: your own comment on the code, neither an AI proposal nor a
    /// reply to GitHub, that the agent hasn't answered since you last wrote.
    #[must_use]
    pub fn for_agent(&self) -> bool {
        self.proposal.is_none()
            && self.reply_to.is_none()
            && (!self.body.trim().is_empty() || self.suggestion.is_some())
            && self.replies.last().is_none_or(|r| r.from == "you")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum FileCategory {
    Generated,
    Test,
    Docs,
    Formatting,
}

/// A few files that belong together, in the order to read them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct GuideChapter {
    pub title: String,
    pub why: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct AskTurn {
    pub question: String,
    pub answer: String,
    pub at: i64,
}

/// A conversation with the agent about some lines, kept for the review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AskThread {
    pub id: String,
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
    pub turns: Vec<AskTurn>,
    /// The agent's session, so a follow-up continues the same conversation.
    pub session_id: Option<String>,
    pub updated_at: i64,
    /// The lines' text when asked, to follow them when the file changes.
    pub anchor: Vec<String>,
    /// The lines are gone from the file: kept to read, but no longer placed or continued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub outdated: Option<bool>,
}

/// A file's part of a review's patch, as the file list has it: its header (up to the first hunk)
/// and how many lines it adds and removes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct PatchFile {
    pub head: String,
    pub add: u32,
    pub del: u32,
}

/// Where the repository's pages are on its host, read from git alone: the origin's address
/// says it, with no sign-in and no API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HostWeb {
    /// The repository's page: `https://host/owner/name`.
    pub url: String,
    /// How the host writes its addresses; an unknown host is taken to write them as GitHub does.
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"github\" | \"gitlab\" | \"bitbucket\" | \"gitea\"")
    )]
    pub kind: &'static str,
    /// The host's name: `github.com`.
    pub host: String,
    /// A commit of this branch the host has, for a link to a file's lines; none when the branch
    /// was never pushed.
    pub commit: Option<String>,
    /// The branch, when one is checked out and pushed.
    pub branch: Option<String>,
    /// The pull request the review was opened for.
    pub pr: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ReviewData {
    /// Where the repository is on its host; none without an origin nit can read.
    pub web: Option<HostWeb>,
    pub repo: String,
    pub branch: String,
    pub base: String,
    /// The base is the origin's default branch, taken because the host wasn't asked which
    /// branch the pull request is against.
    pub base_assumed: bool,
    pub merge_base: String,
    /// Each file's part of the patch, in the patch's order.
    pub files: Vec<PatchFile>,
    /// The whole patch, when it is small enough to send with the list; a bigger one is fetched
    /// apart, by its fingerprint.
    pub patch: Option<String>,
    /// The patch's fingerprint: the same patch has the same one.
    pub rev: String,
    /// The page said it has this patch (`have`): the file list and the patch aren't sent again.
    pub same: bool,
    /// How many changes to the working tree this review includes; none when another branch is
    /// checked out, which it can't follow.
    pub seen: Option<u64>,
    pub drafts: Vec<Draft>,
    /// Changed files that aren't the change itself: generated, tests, docs (others are code).
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "Record<string, FileCategory>")
    )]
    pub categories: BTreeMap<String, FileCategory>,
    /// Files marked viewed whose diff hasn't changed since.
    pub viewed: Vec<String>,
    /// Files marked viewed whose diff has changed since: to look at again.
    pub changed_since_viewed: Vec<String>,
    pub asks: Vec<AskThread>,
    /// The reading order for the files, if one was asked for.
    pub guide: Option<Vec<GuideChapter>>,
    /// The last co-review of this review, when there was one.
    pub coreview: Option<CoReview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct FileContents {
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Your preferences, shared by every review: the page's settings screen, field for field. The
/// page's `DEFAULT_PREFS` is written from `Prefs::default()`.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    /// Code size in the diff and files, px.
    #[serde(serialize_with = "js_number")]
    pub font_size: f64,
    /// The code font, by family name; empty is nit's mono stack.
    pub code_font: String,
    /// Long lines wrap instead of scrolling sideways.
    pub wrap: bool,
    /// A review opens in focus mode: the code alone.
    pub focus: bool,
    /// Which colours added, removed and warnings take, for how you see them.
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"standard\" | \"red-green\" | \"blue-yellow\"")
    )]
    pub color_vision: String,
    /// Nothing slides, fades or spins; also when the system asks for it.
    pub reduce_motion: bool,
    /// How changed lines are marked in the gutter.
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"bars\" | \"classic\" | \"none\"")
    )]
    pub indicators: String,
    /// How a changed line shows what changed in it: by syntax token (words where nit can't read
    /// the language), by word, by character.
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"syntax\" | \"word\" | \"char\" | \"none\"")
    )]
    pub inline_changes: String,
    /// The whole file beside its diff, changes and comments marked; without it the diff has a scrollbar.
    pub minimap: bool,
    /// The function or class you're in stays at the top as you scroll.
    pub sticky_scroll: bool,
    /// Each line of a diff says who last changed it and when.
    pub blame: bool,
    /// Claude Code's model, by the name Claude Code lists it under; `default` is its own choice.
    pub model: String,
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"default\" | \"low\" | \"medium\" | \"high\" | \"xhigh\" | \"max\"")
    )]
    pub effort: String,
    /// Co-review may propose nitpicks (at most two).
    pub nits: bool,
    /// How Claude signs in: Claude Code's own login, or the API key saved in nit (your keychain).
    pub auth: Auth,
    /// Files set aside in the file list (and skipped by j/k); search and links still open them.
    pub hide_generated: bool,
    pub hide_tests: bool,
    pub hide_docs: bool,
    pub hide_viewed: bool,
    /// Diff ignoring whitespace (git diff -w); files where only whitespace changed are set aside.
    pub hide_whitespace: bool,
    /// Changes that only move line breaks: a call reflowed over more lines.
    pub hide_layout: bool,
    /// Those, where a trailing comma was also added or dropped.
    pub hide_trailing_commas: bool,
    /// One-line imports put in another order.
    pub hide_import_order: bool,
    /// List files in the reading order (when there is one) instead of as a tree.
    pub guided: bool,
    /// What runs AI (questions, the reading order, co-review, applying comments): an API key
    /// (`nit`), Claude Code, Codex, or any agent that speaks ACP. `auto`: an API key when a key or
    /// a model server is saved for it, else Claude Code.
    pub reviewer: Reviewer,
    /// The account that runs AI everywhere, over `reviewer`; empty is none.
    pub ai_account: String,
    /// Whose API nit's own engine calls; `auto` is the first saved: Anthropic, `OpenAI`, a model
    /// server.
    #[serde(with = "auto_or")]
    #[cfg_attr(any(test, feature = "testing"), ts(type = "\"auto\" | KeyProvider"))]
    pub nit_provider: Option<KeyProvider>,
    /// The model, as the provider names it; empty is Claude Opus on Anthropic.
    pub nit_model: String,
    /// A server that speaks `OpenAI`'s chat API, up to its version: `http://localhost:11434/v1`.
    pub nit_url: String,
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"default\" | \"low\" | \"medium\" | \"high\" | \"xhigh\" | \"max\"")
    )]
    pub nit_effort: String,
    /// How Codex signs in: its own login (`codex login`), or the `OpenAI` key saved in nit.
    pub codex_auth: Auth,
    /// A Codex model name; empty is Codex's own default.
    pub codex_model: String,
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"default\" | \"low\" | \"medium\" | \"high\" | \"xhigh\"")
    )]
    pub codex_effort: String,
    /// The agent nit knows by name (`opencode`, `antigravity-acp`), when `reviewer` is `acp`; empty to
    /// use `acp_command`.
    pub acp_agent: String,
    /// The command of an ACP agent nit doesn't know by name: `my-agent --acp`.
    pub acp_command: String,
    /// The ACP agent's model, as the agent names it; empty is its own.
    pub acp_model: String,
    /// How hard the ACP agent thinks, as the agent names it; empty is its own.
    pub acp_effort: String,
    /// How often an open pull request is checked for changes, in seconds; 0 is off.
    pub poll_seconds: u64,
    /// Files marked viewed are kept the same here and on the pull request.
    pub sync_viewed: bool,
    /// The least severe security finding shown, from any scanner.
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"low\" | \"medium\" | \"high\" | \"critical\"")
    )]
    pub security_severity: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            font_size: 12.5,
            code_font: String::new(),
            wrap: false,
            focus: false,
            color_vision: "standard".into(),
            reduce_motion: false,
            indicators: "bars".into(),
            inline_changes: "syntax".into(),
            minimap: true,
            sticky_scroll: true,
            blame: false,
            model: "default".into(),
            effort: "default".into(),
            nits: true,
            auth: Auth::Login,
            hide_generated: true,
            hide_tests: false,
            hide_docs: false,
            hide_viewed: false,
            hide_whitespace: false,
            hide_layout: false,
            hide_trailing_commas: false,
            hide_import_order: false,
            guided: true,
            reviewer: Reviewer::Auto,
            ai_account: String::new(),
            nit_provider: None,
            nit_model: String::new(),
            nit_url: String::new(),
            nit_effort: "default".into(),
            codex_auth: Auth::Login,
            codex_model: String::new(),
            codex_effort: "default".into(),
            acp_agent: String::new(),
            acp_command: String::new(),
            acp_model: String::new(),
            acp_effort: String::new(),
            poll_seconds: 30,
            sync_viewed: true,
            security_severity: "low".into(),
        }
    }
}

/// An agent's sign-in, as the page sees it (`AuthStatus` and `CodexStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub installed: bool,
    pub logged_in: bool,
    pub method: Option<String>,
    /// Who is signed in, by the agent's own words (an email or an account name); `None` when the
    /// agent doesn't say. nit compares this to an account's `signed-in-as`.
    pub account: Option<String>,
    /// An API key is saved in nit (your keychain). The key itself never leaves the server.
    pub has_key: bool,
}

/// What a failed job or agent run needs from you: a sign-in, or a new key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum Needs {
    ClaudeSignIn,
    CodexSignIn,
    /// The `OpenAI` key saved for Codex was refused.
    OpenaiKey,
}

/// What runs AI: nit's own engine on an API key, Claude Code, Codex, or another agent over ACP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum AiWay {
    Nit,
    Claude,
    Codex,
    Acp,
}

/// Whose API an API key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum KeyProvider {
    Anthropic,
    Openai,
    Compatible,
}

/// No provider picked is `auto`, in config.toml and on the wire.
mod auto_or {
    use serde::de::IntoDeserializer;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::KeyProvider;

    const AUTO: &str = "auto";

    // serde's `with` hands the field over by reference.
    #[allow(clippy::ref_option, clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(v: &Option<KeyProvider>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(p) => p.serialize(s),
            None => s.serialize_str(AUTO),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeyProvider>, D::Error> {
        let word = String::deserialize(d)?;
        if word == AUTO {
            return Ok(None);
        }
        KeyProvider::deserialize(word.into_deserializer()).map(Some)
    }
}

/// How an agent signs in, as the page spells it (config.toml says `account` and `api-key`): its
/// own login, or the API key saved in nit (your keychain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum Auth {
    Login,
    ApiKey,
}

impl From<SignIn> for Auth {
    fn from(sign_in: SignIn) -> Self {
        match sign_in {
            SignIn::Account => Self::Login,
            SignIn::ApiKey => Self::ApiKey,
        }
    }
}

impl From<Auth> for SignIn {
    fn from(auth: Auth) -> Self {
        match auth {
            Auth::Login => Self::Account,
            Auth::ApiKey => Self::ApiKey,
        }
    }
}

/// `auto` is none.
impl From<Provider> for Option<KeyProvider> {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::Auto => None,
            Provider::Anthropic => Some(KeyProvider::Anthropic),
            Provider::Openai => Some(KeyProvider::Openai),
            Provider::Compatible => Some(KeyProvider::Compatible),
        }
    }
}

/// What Settings → AI picked, or what `auto` would take, whether or not it can run now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct AiChoice {
    pub runs: AiWay,
    /// Whose API key it runs on; none on a subscription or an agent's own sign-in.
    pub key: Option<KeyProvider>,
}

/// How AI runs now (`/api/ai/runs`, `nit status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct AiRuns {
    /// None when nothing can run, and `why` says what is missing.
    pub runs: Option<AiWay>,
    /// nit's own engine's provider, as a person reads it, when `runs` is `nit`.
    pub provider: Option<String>,
    pub why: String,
    pub chosen: AiChoice,
}

/// What a read-only job is for: a co-review, a question about some lines, the reading guide, or
/// rules for REVIEW.md from past reviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    Review,
    Ask,
    Guide,
    Learn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Dropped {
    pub reason: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Place {
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
}

/// The guidelines a job had: in the prompt, and listed for it to read.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct JobGuidelines {
    pub inline: Vec<String>,
    pub indexed: usize,
}

/// What a co-review looks hardest at; `general` is everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Lens {
    #[default]
    General,
    Structure,
    Security,
    Data,
    Api,
    Performance,
    Risks,
}

/// A changed file a co-review read, and what it checked there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Covered {
    pub path: String,
    pub note: String,
}

/// What a co-review followed beyond the diff ("the 6 callers of `resolveToken`"), and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Traced {
    pub what: String,
    pub evidence: Vec<String>,
}

/// Something a co-review looked into and let go, with why it is fine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Cleared {
    pub path: String,
    pub line: Option<u32>,
    pub concern: String,
    pub why: String,
    pub evidence: Vec<String>,
}

/// Something a co-review could not verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Unchecked {
    pub path: Option<String>,
    pub what: String,
}

/// What a co-review thought of how the change is built: a line always, and what it noticed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct Structure {
    pub said: String,
    pub notes: Vec<StructureNote>,
}

/// One thing about the change's structure, short of a comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct StructureNote {
    pub path: Option<String>,
    pub line: Option<u32>,
    pub note: String,
}

/// An earlier proposal that commits pushed since resolved, as it read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct ResolvedNote {
    pub path: String,
    pub line: u32,
    pub body: String,
}

/// What a co-review did, kept per review whether or not it proposed anything: an empty review
/// reads as "covered, nothing to raise". Every path in it was checked against the diff.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", default)]
pub struct CoReview {
    pub at: i64,
    /// How many files the change had when it was reviewed.
    pub files: usize,
    pub found: usize,
    pub dropped: Vec<Dropped>,
    pub summary: Option<String>,
    pub covered: Vec<Covered>,
    pub traced: Vec<Traced>,
    pub cleared: Vec<Cleared>,
    /// What the reviewer still couldn't verify after nit sent it back to check (`coreview::open`).
    pub unchecked: Vec<Unchecked>,
    /// Changed behaviour no test in the change touches, by nit's own reading: about the tests,
    /// not something the reviewer failed to check.
    pub untested: Vec<Unchecked>,
    /// Changed code the reviewer did not say it read (generated files and docs don't count).
    pub unread: Vec<String>,
    pub guidelines: JobGuidelines,
    /// The focus it was asked for.
    pub lens: Lens,
    /// The commit it reviewed: the next one reviews only what came after it.
    pub head: String,
    /// It reviewed only the changes since this commit, the last co-review's.
    pub since: Option<String>,
    /// Earlier proposals the commits since resolved, taken off the diff.
    pub resolved: Vec<ResolvedNote>,
    /// What it thought of how the change is built.
    pub structure: Structure,
    /// What it made of each of the scanners' findings it was given: whether it matters in this
    /// code.
    pub security: Vec<SecurityVerdict>,
}

/// A co-review's word on one scanner's finding, matched to it by scanner, path and rule: a
/// scanner can't tell whether the code reaches what it found, and the co-review read whether it
/// does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SecurityVerdict {
    pub scanner: String,
    pub path: String,
    pub rule: String,
    pub matters: bool,
    pub why: String,
}

/// Where a job or an agent pass is, in the same lowercase word on the wire and in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Running,
    Done,
    Stopped,
    Failed,
    /// An agent pass whose changes were taken back.
    Undone,
}

impl RunState {
    /// How a run ended: stopped when it was asked to stop, else failed on an error, else done.
    #[must_use]
    pub fn ended(stopped: bool, error: Option<&str>) -> Self {
        if stopped {
            Self::Stopped
        } else if error.is_some() {
            Self::Failed
        } else {
            Self::Done
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    #[cfg_attr(
        any(test, feature = "testing"),
        ts(type = "\"running\" | \"done\" | \"stopped\" | \"failed\"")
    )]
    pub state: RunState,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub error: Option<String>,
    /// What the failure needs from you before it can run again, when the page can offer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub needs: Option<Needs>,
    /// review: proposals kept, and findings dropped by nit's checks (with why).
    pub found: usize,
    pub dropped: Vec<Dropped>,
    pub summary: Option<String>,
    /// ask: where, the question, and the answer as it streams.
    pub at: Option<Place>,
    pub question: Option<String>,
    pub answer: String,
    /// ask: the session a follow-up question continues.
    pub session_id: Option<String>,
    pub guidelines: JobGuidelines,
    /// review: what it covered, once it is done.
    #[serde(default)]
    pub report: Option<Box<CoReview>>,
    /// review: how far it is, while it runs.
    #[serde(default)]
    pub progress: Option<JobProgress>,
}

/// How far a co-review is: the parts a large change is reviewed in, and the changed files read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct JobProgress {
    pub parts: usize,
    /// Parts finished.
    pub done: usize,
    /// Changed files read so far, by any part.
    pub read: usize,
    /// Those files, in the order they were first read.
    #[serde(default)]
    pub seen: Vec<String>,
    /// Changed files the parts review.
    pub files: usize,
}

/// What the agent did with one draft comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct AgentOutcome {
    pub id: String,
    pub status: OutcomeStatus,
    pub note: String,
}

/// Whether the agent changed the code for a comment, left it, or has a question about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum OutcomeStatus {
    Done,
    Skipped,
    Question,
}

/// A file a change touched: git's status letter, and its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
pub struct ChangedFile {
    pub status: String,
    pub path: String,
}

/// One agent pass over the drafts, kept per review so results and undo outlive a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    pub id: String,
    pub drafts: Vec<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub state: RunState,
    /// The snapshot trees before and after (`nit-repo`'s snapshot.rs).
    pub before: String,
    pub after: Option<String>,
    pub files: Vec<ChangedFile>,
    pub outcomes: Vec<AgentOutcome>,
    pub error: Option<String>,
    /// What the failure needs from you before it can run again, when the page can offer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub needs: Option<Needs>,
    pub cost_usd: Option<f64>,
    /// The agent's session, resumed by the next pass.
    pub session_id: Option<String>,
}

/// The live stream every open page hears over `/api/live`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LiveEvent {
    Run {
        run: AgentRun,
    },
    Job {
        job: Job,
    },
    Delta {
        text: String,
    },
    Text {
        text: String,
    },
    Tool {
        tool: String,
        target: String,
    },
    /// The code under review changed since the page loaded it: a marker and a refresh, never a
    /// swap under the reader.
    Stale {
        #[serde(flatten)]
        change: CodeChange,
        /// How many changes to the working tree were seen when it was found: a load that
        /// includes as many (`ReviewData::seen`) has it. None for a change on GitHub, which
        /// only a refresh brings here.
        seen: Option<u64>,
    },
    /// A merge, rebase, cherry-pick or revert stopped or ended in the checkout: the page asks for
    /// what is in conflict again.
    Conflicts,
    /// The pull request's conversation, state or checks changed: its new state, applied live.
    Github {
        /// nit-repo's `github::State`, written to the page by its own test (`github.ts`).
        #[cfg_attr(any(test, feature = "testing"), ts(type = "GitHubState"))]
        github: Value,
    },
    /// Drafts were added or answered outside the page (over `nit mcp`).
    Drafts {
        drafts: Vec<Draft>,
    },
    /// Your coding agent's place in the review: whether it is listening, and the comments it
    /// took and hasn't answered yet.
    Desk {
        listening: bool,
        working: Vec<String>,
    },
    /// Files marked viewed or not, in this page, another of the same review, or on GitHub.
    Viewed {
        paths: Vec<String>,
        viewed: bool,
    },
    /// GitHub refused your viewed marks, and why: said once for each reason.
    #[serde(rename = "viewed-refused")]
    ViewedRefused {
        reason: String,
    },
    /// config.toml read again with a different result (a setting, or a problem in the file):
    /// the page asks for its listing again.
    Config,
    /// Settings saved elsewhere (another tab, another repo's nit).
    Settings {
        // Boxed: by far the largest event, and sent only when a setting changes.
        prefs: Box<Prefs>,
        #[cfg_attr(any(test, feature = "testing"), ts(type = "unknown"))]
        theme: Value,
    },
    /// Which nit serves the page, said when it connects: a page from another build reloads.
    Hello {
        version: String,
        build: String,
    },
    /// A newer nit is out; `install` is how this one was installed: binary, brew or source, and
    /// `auto` says nit installs it itself once nothing is running (the setting, which only a
    /// `binary` install acts on).
    Update {
        current: String,
        latest: String,
        #[cfg_attr(
            any(test, feature = "testing"),
            ts(type = "\"binary\" | \"brew\" | \"source\"")
        )]
        install: String,
        auto: bool,
    },
    /// How an update from the page is going: `start`, `download` (`done` of `total` bytes),
    /// `install`, `brew`, then `restart`; and when it began (`since`, ms), the same in every step.
    #[serde(rename = "update-progress")]
    UpdateProgress {
        #[cfg_attr(
            any(test, feature = "testing"),
            ts(
                type = "\"start\" | \"download\" | \"install\" | \"brew\" | \"brew-download\" | \"restart\""
            )
        )]
        stage: String,
        done: u64,
        total: u64,
        since: i64,
    },
    /// The update didn't happen, and why; the running nit is as it was.
    #[serde(rename = "update-failed")]
    UpdateFailed {
        reason: String,
    },
    /// A notification the system can't show (none on this machine, or turned off for nit): an
    /// open tab shows it with the browser's own, if you allowed that. `to` is where a click goes.
    Notify {
        title: String,
        body: String,
        to: String,
    },
    /// A plugin's command started from this page: how it is going, then how it ended.
    Plugin {
        run: PluginRun,
    },
    /// The review's security scan changed: a scanner started, ended, or can't run.
    Security {
        scan: SecurityScan,
    },
}

/// The review's security scan, as the page shows it: every scanner nit knows or a plugin adds,
/// each with how its run stands, GitHub's alerts beside them, and what they found together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SecurityScan {
    /// Counts each change to the review's scan, from when the server started in ms since 1970:
    /// news can pass the answer that started it, and the page keeps the later one.
    pub seq: u64,
    /// The patch and settings it was for: a scan for another patch is an old one.
    pub key: String,
    /// When it started, in ms since the epoch.
    pub started_at: i64,
    /// Each scanner, in the order Settings lists them.
    pub scanners: Vec<ScannerRun>,
    /// What they found in the changed files (in every file with `[security] everything`), worst
    /// first.
    pub findings: Vec<SecurityFinding>,
    /// Findings in files the change doesn't touch, not listed.
    pub outside: usize,
}

impl SecurityScan {
    /// Whether any scanner is still running.
    #[must_use]
    pub fn running(&self) -> bool {
        self.scanners
            .iter()
            .any(|s| s.state == ScannerState::Running)
    }
}

/// One scanner's run in a review's scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ScannerRun {
    /// `trivy`, `gitleaks`; a plugin's `<plugin>.<id>`; GitHub's `dependabot` and
    /// `code-scanning`. Each finding names its scanner by it.
    pub id: String,
    /// What the page calls it: `Trivy`, `Dependabot`.
    pub name: String,
    pub source: ScannerSource,
    pub state: ScannerState,
    /// How long it took, once it ended.
    pub took_ms: Option<u64>,
    /// Its findings in the changed files.
    pub found: usize,
    /// `failed`, `no_access`, `disabled`: what went wrong, in plain words.
    pub error: Option<String>,
    /// The way out, as a command to run: `missing`, the one that installs it; `no_access`, the
    /// one that gives your sign-in the scope.
    pub fix: Option<String>,
    /// Where to read more: how to install it, or the page that turns GitHub's alerts on.
    pub link: Option<String>,
}

/// Where a scanner comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ScannerSource {
    /// One nit knows by name, found on your PATH.
    Nit,
    /// One a plugin of yours adds.
    Plugin,
    /// GitHub's own alerts on the pull request's repository.
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ScannerState {
    /// Turned off in `[security]`.
    Off,
    /// Not on your PATH.
    Missing,
    /// Trivy hasn't downloaded its database yet: nit asks before the first download.
    NeedsDatabase,
    Running,
    Done,
    Failed,
    /// GitHub: your sign-in can't read these alerts.
    NoAccess,
    /// GitHub: the repository has these alerts off.
    Disabled,
}

impl ScannerState {
    /// Whether the run has settled: a co-review waits for no more of it.
    #[must_use]
    pub fn settled(self) -> bool {
        self != Self::Running
    }
}

/// One thing a scanner found, on the lines it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SecurityFinding {
    /// The scanner that found it, by its id.
    pub scanner: String,
    pub path: String,
    pub line: u32,
    pub end: u32,
    pub severity: SecurityLevel,
    /// Its rule: a CVE, a secret's kind, a misconfiguration's id.
    pub rule: String,
    pub title: String,
    /// Where it's explained, when the scanner says.
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SecurityLevel {
    Critical,
    High,
    Medium,
    Low,
}

impl SecurityLevel {
    /// Every level, the most severe first.
    pub const ALL: [Self; 4] = [Self::Critical, Self::High, Self::Medium, Self::Low];

    /// The level in capitals: as Trivy's `--severity` and its rules' tags name it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    /// A level as a scanner or GitHub writes it, in any case; `None` for one nit doesn't know.
    #[must_use]
    pub fn read(word: &str) -> Option<Self> {
        let word = word.trim();
        Self::ALL
            .into_iter()
            .find(|l| l.name().eq_ignore_ascii_case(word))
            .or_else(|| {
                word.eq_ignore_ascii_case("moderate")
                    .then_some(Self::Medium)
            })
    }
}

/// One run of a plugin's command, as the status bar shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PluginRun {
    pub id: String,
    /// The plugin's name, as its folder and its spec say it: `linear`.
    pub plugin: String,
    /// The plugin as a person reads it: `Linear`.
    pub label: String,
    /// The command's id (`linear.open`) and its title.
    pub command: String,
    pub title: String,
    pub state: PluginRunState,
    pub started_at: i64,
    /// The trace the run is part of (W3C, 32 hex digits): the page's span for it, and every line
    /// the run wrote in the plugin's log.
    pub trace_id: String,
    /// What the command said it's doing (`ctx:progress`), while it runs.
    pub progress: Option<String>,
    /// Why it couldn't do it, when `state` is `failed`.
    pub fault: Option<PluginFault>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum PluginRunState {
    Running,
    Done,
    Failed,
    /// You moved on or the review closed: nothing is shown.
    Cancelled,
}

/// What went wrong, in the kinds nit shows the same way for every plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PluginFault {
    pub kind: PluginFaultKind,
    /// The plugin's own words, or the error Lua gave.
    pub message: String,
    /// `rate_limited`: when to try again, in ms since the epoch.
    pub retry_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PluginFaultKind {
    /// No sign-in, or the service refused the one it has.
    SignedOut,
    Forbidden,
    NotFound,
    RateLimited,
    Offline,
    Unavailable,
    /// The plugin's bug: it asked for something nit refuses, or it failed in Lua.
    Invalid,
    Failed,
    /// It ran past its time limit.
    TooLong,
    /// It failed three times in a minute, so nit turned it off.
    Stopped,
}

/// A number as JavaScript prints it: `14`, not `14.0`.
#[allow(clippy::trivially_copy_pass_by_ref, clippy::cast_possible_truncation)]
fn js_number<S: serde::Serializer>(n: &f64, s: S) -> Result<S::Ok, S::Error> {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        s.serialize_i64(*n as i64)
    } else {
        s.serialize_f64(*n)
    }
}

/// Milliseconds since the epoch, as `Date.now()` gives them.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Seconds since the epoch, as GitHub's rate-limit headers count them.
#[must_use]
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How the code under review changed since the page loaded it: told to the page as a stale
/// marker, never applied on its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "testing"), derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CodeChange {
    /// New commits on the head (or on HEAD, locally).
    pub commits: u64,
    /// The head was rewritten: a force-push, a rebase, an amend.
    pub force_pushed: bool,
    /// The base moved: its merge base with the head is another commit.
    pub base_moved: bool,
    /// Files changed in the working tree.
    pub files: bool,
    /// When all of it came while your coding agent was on your comments: the files it changed.
    /// Empty when the change is yours, or partly.
    pub agent: Vec<String>,
}

impl CodeChange {
    #[must_use]
    pub fn any(&self) -> bool {
        self.commits > 0 || self.force_pushed || self.base_moved || self.files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(body: &str) -> Draft {
        let at = Place {
            path: "src/pay.ts".into(),
            side: Side::Additions,
            start: 12,
            end: 14,
        };
        Draft::written(at, body.into())
    }

    fn reply(from: &str, body: &str) -> Reply {
        Reply {
            from: from.into(),
            body: body.into(),
            at: 2,
            files: Vec::new(),
            before: None,
            after: None,
        }
    }

    #[test]
    fn a_comment_is_the_agents_until_it_answers_and_again_when_you_do() {
        let mut d = written("read it once?");
        assert!(d.for_agent());
        d.replies.push(reply("agent", "Done."));
        assert!(!d.for_agent());
        d.replies.push(reply("you", "Not quite."));
        assert!(d.for_agent());
        let reply = Draft {
            reply_to: Some("PRRT_1".into()),
            ..written("ok")
        };
        assert!(!reply.for_agent(), "a reply to GitHub is conversation");
        assert!(!written("  ").for_agent(), "an empty draft asks nothing");
    }
}
