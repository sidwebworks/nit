//! Which agent runs a job and how: the reviewer chosen in Settings, its key or sign-in, its
//! effort, the conversation it may resume, and what to say when it can't start.

use std::path::Path;
use std::time::Duration;

use nit_agents::api::{Kind, Provider};
use nit_agents::transport::TransportError;
use nit_agents::{acp, catalog};
use nit_agents::{AgentError, Credential, Effort, Failure, FailureClass};
use serde::de::IntoDeserializer;
use serde::Deserialize;

use super::auth::{claude_status, codex_status};
use nit_app::conf::page::{account_home, prefs_now, prefs_now_for, AccountUse};
use nit_app::conf::settings::{AccountAgent, RepoScope, Reviewer as Picked, SignIn};
use nit_app::keychain;
use nit_app::types::{AiChoice, AiRuns, AiWay, Auth, JobKind, KeyProvider, Needs, Prefs};

pub(super) const SIGN_IN_ERROR: &str = "Claude isn't signed in, or its sign-in expired.";
pub(super) const API_KEY_ERROR: &str =
    "The API key saved in nit was refused. Replace it in Settings → AI.";
pub(super) const CODEX_SIGN_IN_ERROR: &str = "Codex isn't signed in, or its sign-in expired.";
pub(super) const CODEX_KEY_ERROR: &str =
    "The OpenAI API key saved in nit was refused. Replace it in Settings → AI.";

/// Why a job or pass couldn't start or didn't finish, in words for the page, and what it needs
/// from you when the page can offer it (a sign-in, a new key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub text: String,
    pub needs: Option<Needs>,
}

impl Failed {
    fn needing(text: &str, needs: Needs) -> Self {
        Self {
            text: text.to_owned(),
            needs: Some(needs),
        }
    }
}

impl From<String> for Failed {
    fn from(text: String) -> Self {
        Self { text, needs: None }
    }
}

impl From<&str> for Failed {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Which agent works for the review: Settings' reviewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reviewer {
    Claude,
    Codex,
    /// Any agent that speaks the Agent Client Protocol: one nit knows by name, or Settings'
    /// command.
    Acp,
    /// nit's own engine: a model through its provider's API on a saved key, nothing installed.
    Nit,
}

/// Codex's, an ACP agent's and nit's own engine's conversations are stored marked, so one is
/// never resumed with another agent; Claude Code's go unmarked, as they always have.
fn mark_of(reviewer: Reviewer) -> &'static str {
    match reviewer {
        Reviewer::Claude => "",
        Reviewer::Codex => "codex-",
        Reviewer::Acp => "acp-",
        Reviewer::Nit => "nit-",
    }
}

const MARKED: [Reviewer; 3] = [Reviewer::Codex, Reviewer::Acp, Reviewer::Nit];

fn mark(reviewer: Reviewer, id: &str) -> String {
    format!("{}{id}", mark_of(reviewer))
}

/// The conversation `saved` names, when it is this reviewer's to resume.
fn resumable(reviewer: Reviewer, saved: Option<&str>) -> Option<String> {
    let saved = saved?;
    if reviewer == Reviewer::Claude {
        let other = MARKED.iter().any(|&r| saved.starts_with(mark_of(r)));
        return (!other).then(|| saved.to_owned());
    }
    saved.strip_prefix(mark_of(reviewer)).map(str::to_owned)
}

/// Which agent runs a pass, with what only that agent takes.
#[derive(Debug, Clone)]
pub enum RunsOn {
    Claude(Credential),
    Codex(Credential),
    /// The agent's command, and what to set on its sessions by category: its model, how hard it
    /// thinks.
    Acp {
        command: Vec<String>,
        choices: Vec<(String, String)>,
    },
    /// nit's own engine: where it sends its requests, and on what key.
    Nit(Provider),
}

/// Who runs a pass, on whose login, and how hard it thinks: from Settings, as the pass starts.
#[derive(Debug, Clone)]
pub struct Setup {
    pub runs: RunsOn,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    /// The login folder for a command-line agent's account, `~` expanded; `None` is the agent's
    /// default login.
    pub config_dir: Option<String>,
    /// Which account or ACP agent it runs on, when it isn't the agent's default login. One can't
    /// read another's conversations, so what is saved of one is marked with it.
    pub login: Option<String>,
}

impl Setup {
    /// How the conversation `id` is saved: marked with who it is with ([`Setup::resumable`]).
    pub(super) fn mark(&self, id: &str) -> String {
        let id = mark(self.reviewer(), id);
        match &self.login {
            Some(login) => format!("@{login}/{id}"),
            None => id,
        }
    }

    /// The conversation `saved` names, when it was with this agent on this login.
    pub(super) fn resumable(&self, saved: Option<&str>) -> Option<String> {
        let saved = saved?;
        let id = match &self.login {
            Some(login) => saved.strip_prefix(&format!("@{login}/"))?,
            None => Some(saved).filter(|s| !s.starts_with('@'))?,
        };
        resumable(self.reviewer(), Some(id))
    }

    #[must_use]
    pub fn reviewer(&self) -> Reviewer {
        match self.runs {
            RunsOn::Claude(_) => Reviewer::Claude,
            RunsOn::Codex(_) => Reviewer::Codex,
            RunsOn::Acp { .. } => Reviewer::Acp,
            RunsOn::Nit(_) => Reviewer::Nit,
        }
    }

    /// The login a command-line agent runs on; an ACP agent and nit's own engine bring theirs.
    #[must_use]
    pub fn credential(&self) -> Credential {
        match &self.runs {
            RunsOn::Claude(c) | RunsOn::Codex(c) => c.clone(),
            RunsOn::Acp { .. } | RunsOn::Nit(_) => Credential::External,
        }
    }

    /// Whether a command-line agent runs on a key saved in nit rather than its own login.
    #[must_use]
    pub fn keyed(&self) -> bool {
        matches!(self.credential(), Credential::Key(_))
    }
}

/// What installs Codex, for the page to say when it is missing.
const CODEX_INSTALL: &str = "npm i -g @openai/codex, or brew install codex";

/// The driver for an ACP agent started by `command`.
pub(super) fn acp_driver(command: &[String]) -> acp::AcpDriver {
    acp::AcpDriver::new("acp", "ACP agent", command)
}

pub(super) fn effort(pref: &str) -> Option<Effort> {
    match pref {
        "low" => Some(Effort::Low),
        "medium" => Some(Effort::Medium),
        "high" => Some(Effort::High),
        "xhigh" => Some(Effort::XHigh),
        "max" => Some(Effort::Max),
        _ => None,
    }
}

/// Settings' effort, else the effort a job you wait on gets: questions and the reading guide
/// answer about twice as fast at low effort with the same grounding. `None` is an apply pass.
fn effort_for(pref: &str, kind: Option<JobKind>) -> Option<Effort> {
    effort(pref).or(match kind {
        Some(JobKind::Ask | JobKind::Guide) => Some(Effort::Low),
        _ => None,
    })
}

/// What starts Settings' other agent: the command of the one it names, else the command it
/// spells out.
fn acp_command(agent: &str, command: &str) -> Result<Vec<String>, String> {
    if !agent.is_empty() {
        return catalog::find(agent).map(catalog::Known::command).ok_or_else(|| {
            format!("Settings → AI names an agent nit doesn't know: {agent}. Pick one it lists, or give the command that starts yours in ACP mode.")
        });
    }
    let command: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    if command.is_empty() {
        return Err("Settings → AI is set to another agent, but doesn't say which. Pick one it lists, give the command that starts yours in ACP mode, or pick Claude Code or Codex.".into());
    }
    Ok(command)
}

/// What Settings chose for the other agent, as its driver takes it: nothing for a choice left
/// at the agent's own.
fn acp_choices_wanted(model: &str, effort: &str) -> Vec<(String, String)> {
    [(acp::MODEL, model), (acp::THOUGHT, effort)]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(category, value)| (category.to_owned(), value.to_owned()))
        .collect()
}

/// What another agent lets a session choose between (its models, how hard it thinks), asked of
/// the agent itself: it is started in `root`, opens a session and is closed again. `agent` and
/// `command` as Settings shows them, ahead of their save; the saved ones when `None`.
///
/// # Errors
/// In words for the page: no agent chosen, or it didn't start, sign in or answer in time.
pub async fn acp_choices(
    root: &Path,
    shown: Option<(&str, &str)>,
) -> Result<Vec<acp::Choice>, String> {
    let p = prefs_now();
    let (agent, command) = shown.unwrap_or((&p.acp_agent, &p.acp_command));
    let command = acp_command(agent, command)?;
    let driver = acp_driver(&command);
    match tokio::time::timeout(CHOICES_WAIT, driver.choices(root)).await {
        Ok(Ok(choices)) => Ok(choices),
        Ok(Err(e)) => Err(open_failure(Reviewer::Acp, &e)),
        Err(_) => Err("The agent didn't answer in time.".into()),
    }
}

/// The provider whose API key Settings → AI is on, by its name there, with the key saved for it:
/// what its list of models is asked with. An `account` is asked on its own key and address.
///
/// # Errors
/// In words for the page: that provider has nothing saved to ask with.
pub fn provider_named(name: &str, account: Option<&AccountUse>) -> Result<Provider, String> {
    let named: Result<KeyProvider, serde::de::value::Error> =
        KeyProvider::deserialize(name.into_deserializer());
    let kind = named
        .map(kind_of)
        .map_err(|_| format!("nit knows no provider called {name}."))?;
    let mut p = prefs_now();
    if let Some(account) = account {
        p.nit_url.clone_from(&account.url);
    }
    let here = Here::saved(&p, account);
    engine(Some(kind), &here)?.ok_or_else(|| "Nothing is saved for it yet.".to_owned())
}

/// How long an agent gets to start and list its choices.
const CHOICES_WAIT: Duration = Duration::from_secs(20);

/// Who runs a pass of `kind` (`None` for an apply pass), for the repository `repo` when known.
///
/// # Errors
/// The pass's failure, in words for the page: what is missing for the way Settings chose, and
/// the cheapest fix.
pub async fn setup(kind: Option<JobKind>, repo: Option<&RepoScope>) -> Result<Setup, Failed> {
    let p = prefs_now_for(repo);
    let home = account_home(repo)?;
    // Another agent reads and reviews. Applying comments edits the checkout, which nit can
    // confine only for an agent it knows: that stays with Claude Code.
    if p.reviewer == Picked::Acp && kind.is_some() {
        let command = acp_command(&p.acp_agent, &p.acp_command)?;
        // Its own login always; its own model and effort unless Settings chose from what it
        // offers (`choices`).
        return Ok(Setup {
            runs: RunsOn::Acp {
                command,
                choices: acp_choices_wanted(&p.acp_model, &p.acp_effort),
            },
            model: None,
            effort: None,
            config_dir: None,
            login: Some(p.acp_agent).filter(|agent| !agent.is_empty()),
        });
    }
    let (chosen, here) = weighed(&p, home.as_ref()).await;
    if let Some(reason) = wrong_account(home.as_ref(), &here) {
        return Err(reason.into());
    }
    let way = route(chosen, &here)?;
    let Here {
        anthropic_key,
        openai_key,
        ..
    } = here;
    let credential = |key: Option<String>, keyed: bool| {
        key.filter(|_| keyed)
            .map_or(Credential::External, Credential::Key)
    };
    let login = home.as_ref().map(|home| home.name.clone());
    Ok(match way {
        Way::Codex { key } => Setup {
            login,
            runs: RunsOn::Codex(credential(openai_key, key)),
            model: Some(p.codex_model.trim().to_owned()).filter(|m| !m.is_empty()),
            effort: effort_for(&p.codex_effort, kind),
            config_dir: codex_dir(home.as_ref()),
        },
        Way::Claude { key } => Setup {
            login,
            runs: RunsOn::Claude(credential(anthropic_key, key)),
            model: Some(p.model.trim().to_owned()).filter(|m| !m.is_empty() && m != "default"),
            effort: effort_for(&p.effort, kind),
            config_dir: claude_dir(home.as_ref()),
        },
        Way::Nit(provider) => Setup {
            login,
            runs: RunsOn::Nit(provider),
            model: Some(p.nit_model.trim().to_owned()).filter(|m| !m.is_empty()),
            effort: effort_for(&p.nit_effort, kind),
            config_dir: None,
        },
    })
}

/// The account folder for a Claude login, else `None` for the default.
fn claude_dir(home: Option<&AccountUse>) -> Option<String> {
    home.filter(|a| a.agent == AccountAgent::Claude && !a.folder.is_empty())
        .map(|a| a.folder.clone())
}

/// The account folder for a Codex login, else `None` for the default.
fn codex_dir(home: Option<&AccountUse>) -> Option<String> {
    home.filter(|a| a.agent == AccountAgent::Codex && !a.folder.is_empty())
        .map(|a| a.folder.clone())
}

/// Why `home`'s account can't run: its API key isn't saved, or its folder is signed into an
/// account other than the one it was set up for. `None` when the agent doesn't say who is.
fn wrong_account(home: Option<&AccountUse>, here: &Here) -> Option<String> {
    let home = home?;
    let (cli, key) = match (home.agent, home.provider) {
        (AccountAgent::Claude, _) | (AccountAgent::Nit, KeyProvider::Anthropic) => {
            (&here.claude, &here.anthropic_key)
        }
        (AccountAgent::Codex, _) | (AccountAgent::Nit, KeyProvider::Openai) => {
            (&here.codex, &here.openai_key)
        }
        // Its server may want no key.
        (AccountAgent::Nit, KeyProvider::Compatible) => return None,
    };
    if home.sign_in == SignIn::ApiKey {
        return key.is_none().then(|| {
            format!("No API key is saved for the account \"{}\". Add it again with its key in Settings → AI & MCP.", home.name)
        });
    }
    let expected = home.signed_in_as.as_deref()?.trim();
    if expected.is_empty() {
        return None;
    }
    let signed_in_as = cli.account.as_deref()?.trim();
    if signed_in_as.is_empty() || signed_in_as.eq_ignore_ascii_case(expected) {
        None
    } else {
        let what = match home.agent {
            AccountAgent::Claude => "Claude Code",
            AccountAgent::Codex | AccountAgent::Nit => "Codex",
        };
        Some(format!(
            "The account \"{}\" is {what} signed in as {signed_in_as}, not {expected}. Sign {what} in to {expected}, or pick another account in Settings → AI.",
            home.name
        ))
    }
}

/// What Settings → AI chose and what this machine has, as the router weighs them. Only the CLI
/// that may run is asked about: `claude auth status` takes a second.
async fn weighed(p: &Prefs, home: Option<&AccountUse>) -> (Chosen, Here) {
    let mut here = Here::saved(p, home);
    let chosen = Chosen::of(p);
    match chosen {
        Chosen::Codex { .. } => {
            here.codex = Cli::of(&codex_status(codex_dir(home).as_deref()).await);
        }
        Chosen::Claude { .. } | Chosen::Auto { .. } => {
            here.claude = Cli::of(&claude_status(claude_dir(home).as_deref()).await);
        }
        Chosen::Nit { .. } => {}
    }
    (chosen, here)
}

/// How AI runs now and why, for nit itself (`nit status`, the page with no review open): the
/// global default, as [`decided_for`] with no repository.
pub async fn decided() -> AiRuns {
    decided_for(None).await
}

/// How AI runs now and why for the repository `repo` (none for nit itself), for the page and
/// `nit status`: the review's `[repo."…".ai]` override laid over the global `[ai]`.
pub async fn decided_for(repo: Option<&RepoScope>) -> AiRuns {
    let p = prefs_now_for(repo);
    let account = account_home(repo);
    if p.reviewer == Picked::Acp && account.is_ok() {
        AiRuns {
            runs: Some(AiWay::Acp),
            provider: None,
            why: "Picked in Settings → AI.".into(),
            chosen: AiChoice {
                runs: AiWay::Acp,
                key: None,
            },
        }
    } else {
        let (home, unknown) = match account {
            Ok(home) => (home, None),
            Err(why) => (None, Some(why)),
        };
        let (chosen, here) = weighed(&p, home.as_ref()).await;
        if let Some(reason) = unknown.or_else(|| wrong_account(home.as_ref(), &here)) {
            return AiRuns {
                runs: None,
                provider: None,
                why: reason,
                chosen: picked(chosen, &here),
            };
        }
        let both = torn(chosen, &here);
        let (runs, why, provider) = match route(chosen, &here) {
            Ok(way) => {
                let why = match chosen {
                    _ if both => "Not picked: your subscription comes before a saved API key.",
                    Chosen::Auto { .. } if matches!(way, Way::Nit(_)) => {
                        "Not picked: an API key is saved."
                    }
                    Chosen::Auto { .. } => "Not picked: no API key is saved.",
                    _ => "Picked in Settings → AI.",
                };
                let provider = match &way {
                    Way::Nit(p) => Some(p.name().to_owned()),
                    _ => None,
                };
                (Some(way.ai()), why.to_owned(), provider)
            }
            Err(why) => (None, why.text, None),
        };
        AiRuns {
            runs,
            provider,
            why,
            chosen: picked(chosen, &here),
        }
    }
}

/// What `chosen` takes, whether or not it can run: as [`route`] decides, with what is missing
/// left out. nit's own engine with nothing saved is on the provider named, else Anthropic.
fn picked(chosen: Chosen, here: &Here) -> AiChoice {
    let on = |runs, key| AiChoice { runs, key };
    let saved = |provider| {
        engine(provider, here)
            .ok()
            .flatten()
            .map(|p| key_of(p.kind))
    };
    match chosen {
        Chosen::Auto { .. } if torn(chosen, here) => on(AiWay::Claude, None),
        Chosen::Auto {
            provider,
            claude_key,
        } => match saved(provider) {
            Some(key) => on(AiWay::Nit, Some(key)),
            None => on(AiWay::Claude, claude_key.then_some(KeyProvider::Anthropic)),
        },
        Chosen::Nit { provider } => on(
            AiWay::Nit,
            Some(provider.map_or_else(|| saved(None).unwrap_or(KeyProvider::Anthropic), key_of)),
        ),
        Chosen::Claude { key } => on(AiWay::Claude, key.then_some(KeyProvider::Anthropic)),
        Chosen::Codex { key } => on(AiWay::Codex, key.then_some(KeyProvider::Openai)),
    }
}

fn key_of(kind: Kind) -> KeyProvider {
    match kind {
        Kind::Anthropic => KeyProvider::Anthropic,
        Kind::OpenAi => KeyProvider::Openai,
        Kind::Compatible => KeyProvider::Compatible,
    }
}

fn kind_of(key: KeyProvider) -> Kind {
    match key {
        KeyProvider::Anthropic => Kind::Anthropic,
        KeyProvider::Openai => Kind::OpenAi,
        KeyProvider::Compatible => Kind::Compatible,
    }
}

/// Nothing picked, with both an API key saved and Claude Code signed in to its own account:
/// the subscription runs, which costs nothing more, until Settings → AI picks the key.
fn torn(chosen: Chosen, here: &Here) -> bool {
    let Chosen::Auto {
        provider,
        claude_key: false,
    } = chosen
    else {
        return false;
    };
    here.claude.installed && here.claude.signed_in && matches!(engine(provider, here), Ok(Some(_)))
}

/// A command-line agent as the router weighs it.
#[derive(Debug, Clone, Default)]
struct Cli {
    installed: bool,
    signed_in: bool,
    /// Who is signed in, by the agent's own words.
    account: Option<String>,
}

impl Cli {
    fn of(status: &nit_app::types::AuthStatus) -> Self {
        Self {
            installed: status.installed,
            signed_in: status.logged_in,
            account: status.account.clone(),
        }
    }
}

/// What can run on this machine now: the CLI asked about, the keys saved in nit, and the model
/// server Settings names (its address, and its key when it wants one).
#[derive(Default)]
struct Here {
    claude: Cli,
    codex: Cli,
    anthropic_key: Option<String>,
    openai_key: Option<String>,
    server: Option<(String, Option<String>)>,
}

impl Here {
    /// The keys and model server saved in nit; no command-line agent asked about yet. An account's
    /// own API key stands in for its agent's, and never falls back to it.
    fn saved(p: &Prefs, home: Option<&AccountUse>) -> Self {
        let mut anthropic_key = keychain::get(keychain::ANTHROPIC);
        let mut openai_key = keychain::get(keychain::OPENAI);
        let mut server_key = keychain::get(keychain::COMPATIBLE);
        if let Some(home) = home.filter(|a| a.sign_in == SignIn::ApiKey) {
            let own = keychain::get(&keychain::account_key(&home.name));
            match (home.agent, home.provider) {
                (AccountAgent::Claude, _) | (AccountAgent::Nit, KeyProvider::Anthropic) => {
                    anthropic_key = own;
                }
                (AccountAgent::Codex, _) | (AccountAgent::Nit, KeyProvider::Openai) => {
                    openai_key = own;
                }
                (AccountAgent::Nit, KeyProvider::Compatible) => server_key = own,
            }
        }
        Self {
            anthropic_key,
            openai_key,
            server: Some(p.nit_url.trim().to_owned())
                .filter(|u| !u.is_empty())
                .map(|url| (url, server_key)),
            ..Self::default()
        }
    }
}

/// What Settings → AI chose, as the router reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chosen {
    /// The default: nit's own engine when something is saved for it, else Claude Code.
    Auto {
        provider: Option<Kind>,
        claude_key: bool,
    },
    Nit {
        provider: Option<Kind>,
    },
    Claude {
        key: bool,
    },
    Codex {
        key: bool,
    },
}

impl Chosen {
    fn of(p: &Prefs) -> Self {
        let provider = p.nit_provider.map(kind_of);
        let claude_key = p.auth == Auth::ApiKey;
        match p.reviewer {
            Picked::Auto => Self::Auto {
                provider,
                claude_key,
            },
            Picked::Nit => Self::Nit { provider },
            // Applying comments for another agent: Claude Code, as before.
            Picked::Claude | Picked::Acp => Self::Claude { key: claude_key },
            Picked::Codex => Self::Codex {
                key: p.codex_auth == Auth::ApiKey,
            },
        }
    }
}

/// How a job runs. `key`: a CLI on the key saved in nit rather than its own login.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    Nit(Provider),
    Claude { key: bool },
    Codex { key: bool },
}

impl Way {
    fn ai(&self) -> AiWay {
        match self {
            Self::Nit(_) => AiWay::Nit,
            Self::Claude { .. } => AiWay::Claude,
            Self::Codex { .. } => AiWay::Codex,
        }
    }
}

const ADD_KEY: &str =
    "add an Anthropic or OpenAI API key, or a model server's address, in Settings → AI";

/// What nit's own engine runs on: the provider Settings names, else the first saved of an
/// Anthropic key, an `OpenAI` key and a model server. `Ok(None)` when nothing is saved.
fn engine(provider: Option<Kind>, here: &Here) -> Result<Option<Provider>, String> {
    let keyed = |kind, key: &Option<String>| {
        key.clone().map(|key| Provider {
            kind,
            base: None,
            key: Some(key),
        })
    };
    let anthropic = || keyed(Kind::Anthropic, &here.anthropic_key);
    let openai = || keyed(Kind::OpenAi, &here.openai_key);
    let server = || {
        here.server.clone().map(|(url, key)| Provider {
            kind: Kind::Compatible,
            base: Some(url),
            key,
        })
    };
    let (found, missing) = match provider {
        None => return Ok(anthropic().or_else(openai).or_else(server)),
        Some(Kind::Anthropic) => (anthropic(), "an Anthropic API key"),
        Some(Kind::OpenAi) => (openai(), "an OpenAI API key"),
        Some(Kind::Compatible) => (server(), "the model server's address"),
    };
    found
        .map(Some)
        .ok_or_else(|| format!("Settings → AI runs on {missing}, but none is saved. Add it there."))
}

/// The one place that decides how a job runs. A key saved for nit's own engine runs it, unless
/// Settings chose a CLI or Claude Code is signed in and you haven't said which (`torn`); with
/// none, Claude Code on its own sign-in, as before. Nothing else is
/// tried behind your back: when the way chosen can't run, what is missing and the cheapest fix.
fn route(chosen: Chosen, here: &Here) -> Result<Way, Failed> {
    let claude = |key: bool| -> Result<Way, Failed> {
        let claude_fix = if here.claude.installed {
            "run claude, then /login"
        } else {
            "install Claude Code (https://claude.com/claude-code) and sign in"
        };
        if key && here.anthropic_key.is_none() {
            Err("Settings → AI runs Claude Code on an API key, but none is saved. Add one there, or switch to your Claude sign-in.".into())
        } else if !here.claude.installed {
            Err(format!("Claude Code isn't installed. To run AI, {ADD_KEY} (nothing to install), or {claude_fix}.").into())
        } else if key || here.claude.signed_in {
            Ok(Way::Claude { key })
        } else {
            Err(
                format!("Claude Code isn't signed in. To run AI, {claude_fix}, or {ADD_KEY}.")
                    .into(),
            )
        }
    };
    match chosen {
        Chosen::Auto { .. } if torn(chosen, here) => claude(false),
        Chosen::Auto {
            provider,
            claude_key,
        } => match engine(provider, here) {
            Ok(Some(provider)) => Ok(Way::Nit(provider)),
            // Nothing saved for the provider named: as with none, Claude Code.
            Ok(None) | Err(_) => claude(claude_key),
        },
        Chosen::Nit { provider } => engine(provider, here)?
            .map(Way::Nit)
            .ok_or_else(|| format!("Nothing is saved to run AI on: {ADD_KEY}.").into()),
        Chosen::Claude { key } => claude(key),
        Chosen::Codex { key } => {
            if key && here.openai_key.is_none() {
                Err("Settings → AI is set to use an OpenAI API key for Codex, but none is saved. Add one there, or switch to your Codex sign-in.".into())
            } else if !here.codex.installed {
                Err(format!("nit needs Codex for this. Install it ({CODEX_INSTALL}) and try again, or run AI on an API key.").into())
            } else if key || here.codex.signed_in {
                // Not signed in, Codex retries for half a minute before it gives up: asked first.
                Ok(Way::Codex { key })
            } else {
                Err(Failed::needing(CODEX_SIGN_IN_ERROR, Needs::CodexSignIn))
            }
        }
    }
}

/// A failed turn in nit's words where the reviewer can do something about it.
pub(super) fn failure_text(reviewer: Reviewer, failure: &Failure, keyed: bool) -> Failed {
    let words = match (reviewer, failure.class, keyed) {
        (Reviewer::Claude, FailureClass::Auth, false) => {
            return Failed::needing(SIGN_IN_ERROR, Needs::ClaudeSignIn)
        }
        (Reviewer::Claude, FailureClass::Auth, true) | (Reviewer::Nit, FailureClass::Auth, _) => {
            API_KEY_ERROR
        }
        (Reviewer::Codex, FailureClass::Auth, false) => {
            return Failed::needing(CODEX_SIGN_IN_ERROR, Needs::CodexSignIn)
        }
        (Reviewer::Codex, FailureClass::Auth, true) => {
            return Failed::needing(CODEX_KEY_ERROR, Needs::OpenaiKey)
        }
        (Reviewer::Nit, FailureClass::UsageLimit, _) => {
            "The provider is limiting this key's requests. Try again in a minute."
        }
        (Reviewer::Claude, FailureClass::UsageLimit, _) => {
            "You've reached your Claude usage limit. Try again when it resets."
        }
        (Reviewer::Codex, FailureClass::UsageLimit, _) => {
            "You've reached your Codex usage limit. Try again when it resets."
        }
        _ => failure.message.as_str(),
    };
    words.into()
}

/// Why a session could not be opened, in words for the page.
pub(super) fn open_failure(reviewer: Reviewer, error: &AgentError) -> String {
    match (reviewer, error) {
        (Reviewer::Claude, AgentError::Transport(TransportError::NotInstalled { .. })) => {
            "nit needs Claude Code for this. Install it (https://claude.com/claude-code) and try again.".into()
        }
        (Reviewer::Codex, AgentError::Transport(TransportError::NotInstalled { .. })) => {
            format!("nit needs Codex for this. Install it ({CODEX_INSTALL}) and try again.")
        }
        (Reviewer::Acp, AgentError::Transport(TransportError::NotInstalled { program })) => {
            format!("nit couldn't start {program}. Check the agent's command in Settings → AI.")
        }
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_agents::Failure;

    #[test]
    fn failures_say_what_to_do() {
        let failure = Failure::new;
        let auth = failure(FailureClass::Auth, "Invalid API key · Fix external API key");
        let said = |reviewer, failure, keyed| {
            let Failed { text, needs } = failure_text(reviewer, failure, keyed);
            (text, needs)
        };
        let words = |text: &str, needs| (text.to_owned(), needs);
        assert_eq!(
            said(Reviewer::Claude, &auth, false),
            words(SIGN_IN_ERROR, Some(Needs::ClaudeSignIn))
        );
        assert_eq!(
            said(Reviewer::Claude, &auth, true),
            words(API_KEY_ERROR, None)
        );
        assert_eq!(
            said(Reviewer::Codex, &auth, false),
            words(CODEX_SIGN_IN_ERROR, Some(Needs::CodexSignIn))
        );
        assert_eq!(
            said(Reviewer::Codex, &auth, true),
            words(CODEX_KEY_ERROR, Some(Needs::OpenaiKey))
        );
        let other = failure(FailureClass::Provider, "Overloaded");
        assert_eq!(
            said(Reviewer::Claude, &other, false),
            words("Overloaded", None)
        );
    }

    fn cli(installed: bool, signed_in: bool) -> Cli {
        Cli {
            installed,
            signed_in,
            account: None,
        }
    }

    fn keys(anthropic: bool, openai: bool, server: bool) -> Here {
        Here {
            anthropic_key: anthropic.then(|| "a".to_owned()),
            openai_key: openai.then(|| "o".to_owned()),
            server: server.then(|| ("http://localhost:11434/v1".to_owned(), None)),
            ..Here::default()
        }
    }

    fn kind(way: Result<Way, Failed>) -> Option<Kind> {
        match way {
            Ok(Way::Nit(p)) => Some(p.kind),
            _ => None,
        }
    }

    const AUTO: Chosen = Chosen::Auto {
        provider: None,
        claude_key: false,
    };

    /// Settings shows Claude Code running then too: not picked, a provider is only a provider.
    #[test]
    fn not_picked_a_provider_with_nothing_saved_leaves_it_to_claude_code() {
        let mut here = keys(false, true, false);
        here.claude = cli(true, true);
        let auto = Chosen::Auto {
            provider: Some(Kind::Anthropic),
            claude_key: false,
        };
        assert!(matches!(route(auto, &here), Ok(Way::Claude { key: false })));
    }

    /// The users' case: a saved key runs nit's own engine, Claude Code installed or not.
    #[test]
    fn a_saved_key_runs_nits_own_engine() {
        let mut here = keys(true, false, false);
        assert_eq!(kind(route(AUTO, &here)), Some(Kind::Anthropic));
        // Installed but not signed in, nothing to weigh it against.
        here.claude = cli(true, false);
        assert_eq!(kind(route(AUTO, &here)), Some(Kind::Anthropic));
        assert!(!torn(AUTO, &here));
        // The first saved, in this order, unless Settings names the provider.
        assert_eq!(
            kind(route(AUTO, &keys(false, true, true))),
            Some(Kind::OpenAi)
        );
        assert_eq!(
            kind(route(AUTO, &keys(false, false, true))),
            Some(Kind::Compatible)
        );
        let server = Chosen::Nit {
            provider: Some(Kind::Compatible),
        };
        assert_eq!(
            kind(route(server, &keys(true, true, true))),
            Some(Kind::Compatible)
        );
    }

    /// A key and a Claude sign-in, never told which: Claude Code keeps running and Settings asks
    /// once. Either answer is a choice that is no longer Automatic, so it isn't asked again.
    #[test]
    fn a_key_and_a_claude_sign_in_ask_once_before_switching() {
        let mut here = keys(true, false, false);
        here.claude = cli(true, true);
        assert_eq!(route(AUTO, &here), Ok(Way::Claude { key: false }));
        assert!(torn(AUTO, &here));
        // An OpenAI key saved earlier for Codex doesn't move a Claude Code user either.
        let mut openai = keys(false, true, false);
        openai.claude = cli(true, true);
        assert_eq!(route(AUTO, &openai), Ok(Way::Claude { key: false }));
        assert!(torn(AUTO, &openai));
        let prefs = |reviewer| Prefs {
            reviewer,
            ..Prefs::default()
        };
        // Yes: nit's own engine, on the key.
        let yes = Chosen::of(&prefs(Picked::Nit));
        assert_eq!(kind(route(yes, &here)), Some(Kind::Anthropic));
        assert!(!torn(yes, &here));
        // No: Claude Code, as before.
        let no = Chosen::of(&prefs(Picked::Claude));
        assert_eq!(route(no, &here), Ok(Way::Claude { key: false }));
        assert!(!torn(no, &here));
        // Unanswered, the default reads as Automatic.
        assert_eq!(Chosen::of(&prefs(Picked::Auto)), AUTO);
    }

    /// A per-repository reviewer override is strict: when that reviewer isn't signed in, AI is
    /// off for the repository rather than falling back to another reviewer or account.
    #[test]
    fn a_repo_override_does_not_fall_back_to_another_reviewer() {
        let mut here = keys(true, true, false);
        here.claude = cli(true, false);
        here.codex = cli(true, true);
        let claude = Chosen::of(&Prefs {
            reviewer: Picked::Claude,
            ..Prefs::default()
        });
        assert!(route(claude, &here).is_err());

        let mut here = keys(true, true, false);
        here.claude = cli(true, true);
        here.codex = cli(true, false);
        let codex = Chosen::of(&Prefs {
            reviewer: Picked::Codex,
            ..Prefs::default()
        });
        assert!(route(codex, &here).is_err());
    }

    /// A repository's `[repo."…".ai]` override is what the router weighs: `reviewer = "claude"`
    /// with Claude not signed in is off rather than falling back, and a `nit` override names its
    /// provider and model on the prefs the router reads.
    #[test]
    fn a_repo_ai_override_is_what_the_router_weighs() {
        use nit_app::conf::file::{read, Loaded};
        use nit_app::conf::page::prefs_for;
        use nit_app::conf::settings::RepoScope;

        let claude = read(
            "[ai]\nreviewer = \"auto\"\n\n[repo.\"github.com/acme\".ai]\nreviewer = \"claude\"\n",
            &Loaded::default(),
        );
        assert!(claude.problems.is_empty(), "{:?}", claude.problems);
        let scope = RepoScope {
            origin: Some("github.com/acme/shop".into()),
            main: std::path::PathBuf::new(),
            pick: None,
        };
        let p = prefs_for(&claude.config, Some(&scope));
        assert_eq!(p.reviewer, Picked::Claude);
        // Claude not signed in: off, no fallback to Codex or nit's engine.
        let mut here = keys(true, true, false);
        here.claude = cli(true, false);
        here.codex = cli(true, true);
        assert!(route(Chosen::of(&p), &here).is_err());

        let nit = read(
            "[ai]\nreviewer = \"auto\"\n\n[repo.\"github.com/acme\".ai]\nreviewer = \"nit\"\n\n[repo.\"github.com/acme\".ai.nit]\nprovider = \"openai\"\nmodel = \"gpt-4o\"\n",
            &Loaded::default(),
        );
        assert!(nit.problems.is_empty(), "{:?}", nit.problems);
        let p = prefs_for(&nit.config, Some(&scope));
        assert_eq!(p.reviewer, Picked::Nit);
        assert_eq!(p.nit_provider, Some(KeyProvider::Openai));
        assert_eq!(p.nit_model, "gpt-4o");
    }

    /// No key and a signed-in CLI stays on the CLI; a CLI chosen runs even with a key saved.
    #[test]
    fn without_a_key_or_with_a_cli_chosen_the_cli_runs() {
        let mut here = keys(false, false, false);
        here.claude = cli(true, true);
        assert_eq!(route(AUTO, &here), Ok(Way::Claude { key: false }));
        let mut here = keys(true, true, false);
        here.claude = cli(true, true);
        let chosen = Chosen::Claude { key: false };
        assert_eq!(route(chosen, &here), Ok(Way::Claude { key: false }));
        here.codex = cli(true, true);
        let chosen = Chosen::Codex { key: false };
        assert_eq!(route(chosen, &here), Ok(Way::Codex { key: false }));
    }

    /// Nothing else is tried: what is missing, and the cheapest fix.
    #[test]
    fn when_the_way_chosen_cant_run_it_says_what_is_missing() {
        let e = route(AUTO, &keys(false, false, false)).unwrap_err();
        assert!(
            e.text.contains("Claude Code isn't installed") && e.text.contains("API key"),
            "{e}"
        );
        let mut here = keys(false, false, false);
        here.claude = cli(true, false);
        let e = route(AUTO, &here).unwrap_err();
        assert!(
            e.text.contains("isn't signed in") && e.text.contains("/login"),
            "{e}"
        );
        // A signed-in Codex isn't run in its place.
        here.codex = cli(true, true);
        assert!(route(Chosen::Claude { key: false }, &here).is_err());
        let e = route(Chosen::Nit { provider: None }, &keys(false, false, false)).unwrap_err();
        assert!(e.text.contains("Nothing is saved to run AI on"), "{e}");
        let openai = Chosen::Nit {
            provider: Some(Kind::OpenAi),
        };
        let e = route(openai, &keys(true, false, false)).unwrap_err();
        assert!(
            e.text.contains("an OpenAI API key, but none is saved"),
            "{e}"
        );
        let e = route(Chosen::Claude { key: true }, &keys(false, false, false)).unwrap_err();
        assert!(e.text.contains("none is saved"), "{e}");
        // The page offers the sign-in by its code, whatever the words.
        let mut codex = keys(false, false, false);
        codex.codex = cli(true, false);
        let e = route(Chosen::Codex { key: false }, &codex).unwrap_err();
        assert_eq!(e.needs, Some(Needs::CodexSignIn));
    }

    #[test]
    fn a_conversation_is_resumed_only_by_the_reviewer_that_had_it() {
        let codex = mark(Reviewer::Codex, "01a1df5b");
        assert_eq!(codex, "codex-01a1df5b");
        assert_eq!(
            resumable(Reviewer::Codex, Some(&codex)).as_deref(),
            Some("01a1df5b")
        );
        assert_eq!(resumable(Reviewer::Claude, Some(&codex)), None);
        assert_eq!(resumable(Reviewer::Codex, Some("b0a25cab")), None);
        assert_eq!(
            resumable(Reviewer::Claude, Some("b0a25cab")).as_deref(),
            Some("b0a25cab")
        );
        assert_eq!(resumable(Reviewer::Claude, None), None);
        let ours = mark(Reviewer::Nit, "18a5");
        assert_eq!(
            resumable(Reviewer::Nit, Some(&ours)).as_deref(),
            Some("18a5")
        );
        assert_eq!(resumable(Reviewer::Claude, Some(&ours)), None);
    }

    #[test]
    fn another_agent_is_started_by_its_name_or_by_a_command() {
        // A name nit knows wins over a command left in Settings.
        assert_eq!(
            acp_command("opencode", "my-agent --acp"),
            Ok(vec!["opencode".to_owned(), "acp".to_owned()])
        );
        assert_eq!(
            acp_command("", " my-agent  --acp "),
            Ok(vec!["my-agent".to_owned(), "--acp".to_owned()])
        );
        assert!(acp_command("nope", "my-agent").is_err_and(|e| e.contains("nope")));
        assert!(acp_command("", "  ").is_err());
        // Only what Settings chose is set: a choice left alone stays the agent's own.
        assert_eq!(
            acp_choices_wanted("deep", ""),
            [("model".to_owned(), "deep".to_owned())]
        );
        assert_eq!(acp_choices_wanted("", ""), []);
    }

    #[test]
    fn an_account_signed_into_someone_else_is_blocked() {
        let work = AccountUse {
            name: "work".into(),
            agent: AccountAgent::Claude,
            provider: KeyProvider::Anthropic,
            url: String::new(),
            folder: "/home/me/.claude-work".into(),
            sign_in: SignIn::Account,
            signed_in_as: Some("me@acme.com".into()),
        };
        let here = |signed_in_as: Option<&str>| Here {
            claude: Cli {
                installed: true,
                signed_in: true,
                account: signed_in_as.map(str::to_owned),
            },
            ..Here::default()
        };
        // The account it was signed in as, case-free: no block.
        assert_eq!(wrong_account(Some(&work), &here(Some("me@acme.com"))), None);
        assert_eq!(wrong_account(Some(&work), &here(Some("Me@ACME.com"))), None);
        // Someone else: blocked, and the message names both.
        let why = wrong_account(Some(&work), &here(Some("you@acme.com"))).unwrap();
        assert!(
            why.contains("you@acme.com") && why.contains("me@acme.com"),
            "{why}"
        );
        // No expectation, or the agent doesn't say who: no block (can't verify).
        let unset = AccountUse {
            signed_in_as: None,
            ..work.clone()
        };
        assert_eq!(
            wrong_account(Some(&unset), &here(Some("you@acme.com"))),
            None
        );
        assert_eq!(wrong_account(Some(&work), &here(None)), None);
    }

    #[test]
    fn a_conversation_is_resumed_only_by_the_login_it_was_with() {
        let on = |login: Option<&str>| Setup {
            runs: RunsOn::Claude(Credential::External),
            model: None,
            effort: None,
            config_dir: None,
            login: login.map(str::to_owned),
        };
        let saved = on(Some("work")).mark("b0a25cab");
        let resumed = |login, saved: &str| on(login).resumable(Some(saved));
        assert_eq!(resumed(Some("work"), &saved).as_deref(), Some("b0a25cab"));
        assert_eq!(resumed(Some("home"), &saved), None);
        assert_eq!(resumed(None, &saved), None);
        // One saved before accounts were marked was with the default login.
        assert_eq!(resumed(None, "b0a25cab").as_deref(), Some("b0a25cab"));
        assert_eq!(resumed(Some("work"), "b0a25cab"), None);
    }

    /// nit's own engine on an account's key: its provider, its address, and never the default key.
    #[test]
    fn a_key_account_runs_nits_engine_on_its_own_provider() {
        let of = |provider, url: &str| AccountUse {
            name: "router".into(),
            agent: AccountAgent::Nit,
            provider,
            url: url.into(),
            folder: String::new(),
            sign_in: SignIn::ApiKey,
            signed_in_as: None,
        };
        let here = Here::default();
        for provider in [KeyProvider::Anthropic, KeyProvider::Openai] {
            let why = wrong_account(Some(&of(provider, "")), &here).unwrap();
            assert!(why.contains("\"router\""), "{why}");
        }
        // A local server wants no key.
        let server = of(KeyProvider::Compatible, "http://localhost:11434/v1");
        assert_eq!(wrong_account(Some(&server), &here), None);
        let provider = provider_named("compatible", Some(&server)).unwrap();
        assert_eq!(provider.base.as_deref(), Some("http://localhost:11434/v1"));
    }

    #[test]
    fn an_account_runs_on_its_own_api_key_and_never_on_the_default_one() {
        let of = |name: &str| AccountUse {
            name: name.into(),
            agent: AccountAgent::Claude,
            provider: KeyProvider::Anthropic,
            url: String::new(),
            folder: String::new(),
            sign_in: SignIn::ApiKey,
            signed_in_as: None,
        };
        keychain::set(keychain::ANTHROPIC, Some("default")).unwrap();
        keychain::set(&keychain::account_key("acme"), Some("acme's")).unwrap();
        keychain::set(&keychain::account_key("globex"), Some("globex's")).unwrap();
        let saved = |home: Option<&AccountUse>| Here::saved(&Prefs::default(), home);
        for (name, key) in [("acme", "acme's"), ("globex", "globex's")] {
            let here = saved(Some(&of(name)));
            assert_eq!(here.anthropic_key.as_deref(), Some(key));
            assert_eq!(wrong_account(Some(&of(name)), &here), None);
        }
        let none = of("none");
        let here = saved(Some(&none));
        assert_eq!(here.anthropic_key, None);
        let why = wrong_account(Some(&none), &here).unwrap();
        assert!(why.contains("\"none\""), "{why}");
        assert_eq!(saved(None).anthropic_key.as_deref(), Some("default"));
        keychain::purge();
        assert_eq!(saved(Some(&of("acme"))).anthropic_key, None);
    }
}
