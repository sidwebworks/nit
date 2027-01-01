//! Settings: config.toml, the keys in the keychain, the editor and checkout commands, and the
//! theme and layout every review shares. A review answers them at `/r/<id>/api/…`, and nit itself
//! at its own address, so Settings opens with no review (`daemon/settings.rs`): one table,
//! [`routes`], for both.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Weak;
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::agent::{not_started, sign_in_routes};
use super::api::{fail, internal, ok, ApiError, ApiResult};
use super::state::{AppState, Shared};
use nit_ai::jobs::NotStarted;
use nit_app::conf::page::{self, prefs_now, AccountUse};
use nit_app::conf::settings::{Account, AccountAgent, RepoAi, SignIn};
use nit_app::conf::{self, file::ConfigFile};
use nit_app::license::License;
use nit_app::store::{home, Store};
use nit_app::types::{KeyProvider, LiveEvent};
use nit_app::{keychain, term};
use nit_repo::config;
use nit_repo::{git, github};

/// What a settings request is answered for: a review, or nit itself with no review open.
pub trait Scope: Clone + Send + Sync + 'static {
    fn store(&self) -> &Store;
    /// Asked before anything that starts AI.
    fn license(&self) -> &License;
    /// The repository whose own settings show beside yours: a review's.
    fn repo(&self) -> Option<&str>;
    /// The review's checkout. Without one, editors and agents start in your home folder.
    fn root(&self) -> Option<&Path>;
    /// The GitHub host an account is asked of.
    fn host(&self, q: &HashMap<String, String>) -> impl Future<Output = Option<String>> + Send;
    /// A setting the review's open pages show was saved.
    fn changed(&self) {}
}

impl Scope for Shared {
    fn store(&self) -> &Store {
        &self.store
    }
    fn license(&self) -> &License {
        self.agent.license()
    }
    fn repo(&self) -> Option<&str> {
        Some(&self.repo)
    }
    fn root(&self) -> Option<&Path> {
        Some(&self.root)
    }
    async fn host(&self, _: &HashMap<String, String>) -> Option<String> {
        git::origin(&self.root).await.map(|r| r.host)
    }
    fn changed(&self) {
        self.push_settings();
    }
}

pub fn routes<S: Scope>() -> Router<S> {
    Router::new()
        .merge(super::languages::writes::<S>())
        .route("/config", get(config_list::<S>))
        .route("/config/{key}", put(config_set::<S>))
        .route("/config/open", post(config_open::<S>))
        .route("/settings/theme", put(save_theme::<S>))
        .route("/settings/layout", patch(save_layout::<S>))
        .route("/settings/prefs", patch(save_prefs::<S>))
        .route("/settings/codex-key", put(save_codex_key))
        .route("/settings/claude-key", put(save_claude_key))
        .route(
            "/settings/compatible-key",
            get(compatible_key).put(save_compatible_key),
        )
        .route(
            "/settings/github",
            get(github_account::<S>).put(save_github_token::<S>),
        )
        .route(
            "/settings/commands",
            get(commands::<S>).patch(save_commands::<S>),
        )
        .route("/agents/choices", get(agent_choices::<S>))
        .route("/ai/models", get(models::<S>))
        .route("/ai/providers", get(providers))
        // How AI runs now, or what is missing: the page says it before you ask, not after.
        .route("/ai/runs", get(ai_runs))
        // A repository's AI override, under `[repo."…".ai]`: the list, and one to save or remove.
        .route(
            "/settings/repo-ai",
            get(repo_ai_list).put(save_repo_ai::<S>),
        )
        .route(
            "/settings/accounts",
            get(accounts_list).put(save_account::<S>),
        )
        .route("/settings/accounts/{name}/status", get(account_status))
        .route(
            "/settings/accounts/{name}/sign-in",
            post(sign_in_account::<S>),
        )
        .merge(sign_in_routes())
}

type Params = Query<HashMap<String, String>>;

/// Every setting, as config.toml holds it, for the page's settings list.
async fn config_list<S: Scope>(State(s): State<S>) -> ApiResult {
    ok(conf::page::listing(ConfigFile::shared(), s.repo()))
}

#[derive(Deserialize)]
struct ConfigSet {
    value: Value,
}

/// `PUT /config/{key}`: sets one key in config.toml (null or its default removes it) and answers
/// with its entry.
async fn config_set<S: Scope>(
    State(s): State<S>,
    UrlPath(key): UrlPath<String>,
    Json(body): Json<ConfigSet>,
) -> ApiResult {
    let file = ConfigFile::shared();
    file.set(s.store(), &key, &body.value)
        .map_err(|e| fail(400, e))?;
    s.changed();
    conf::page::entry(file, s.repo(), &key)
        .map_or_else(|| ok(json!({"key": key, "value": Value::Null})), ok)
}

/// Opens config.toml in your editor, creating it first when there's none.
async fn config_open<S: Scope>(State(s): State<S>) -> ApiResult {
    let file = ConfigFile::shared();
    file.ensure().map_err(|e| fail(500, e))?;
    let home = home();
    config::open_in_editor(s.root().unwrap_or(&home), file.path(), 1)
        .await
        .map_err(|e| fail(502, e))?;
    ok(json!({"ok": true, "file": term::tilde(file.path())}))
}

/// Saves the page's preferences into config.toml and answers with them all.
async fn save_prefs<S: Scope>(State(s): State<S>, Json(body): Json<Value>) -> ApiResult {
    if !body.is_object() {
        return Err(fail(400, "invalid preferences"));
    }
    conf::page::set_all(
        ConfigFile::shared(),
        s.store(),
        &conf::page::prefs_patch(&body),
    )
    .map_err(|e| fail(400, e))?;
    s.changed();
    ok(prefs_now())
}

/// A secret from a settings request: trimmed, `None` to remove it, `Err` when it is not the right shape.
fn secret_in(body: &Value, field: &str, shape: &str) -> Result<Option<String>, ()> {
    match &body[field] {
        Value::Null => Ok(None),
        Value::String(v) => {
            let v = v.trim();
            let re = regex::Regex::new(shape).map_err(|_| ())?;
            if re.is_match(v) {
                Ok(Some(v.to_owned()))
            } else {
                Err(())
            }
        }
        _ => Err(()),
    }
}

fn put_key(body: &Value, shape: &str, wrong: &str, name: &str) -> ApiResult {
    let key = secret_in(body, "key", shape).map_err(|()| fail(400, wrong))?;
    keychain::set(name, key.as_deref())
        .map_err(|e| fail(500, format!("Couldn't reach your keychain: {e}")))?;
    ok(json!({"hasKey": key.is_some()}))
}

/// A provider's API key: its shape, and what is said of one that isn't.
const fn key_shape(provider: KeyProvider) -> (&'static str, &'static str) {
    match provider {
        KeyProvider::Anthropic => (
            r"^sk-ant-[\w-]{20,}$",
            "That isn't an Anthropic API key (they start with sk-ant-).",
        ),
        KeyProvider::Openai => (
            r"^sk-[\w-]{20,}$",
            "That isn't an OpenAI API key (they start with sk-).",
        ),
        KeyProvider::Compatible => (
            r"^\S{8,}$",
            "That isn't an API key: at least 8 characters, no spaces.",
        ),
    }
}

async fn save_codex_key(Json(body): Json<Value>) -> ApiResult {
    let (shape, wrong) = key_shape(KeyProvider::Openai);
    put_key(&body, shape, wrong, keychain::OPENAI)
}

async fn save_claude_key(Json(body): Json<Value>) -> ApiResult {
    let (shape, wrong) = key_shape(KeyProvider::Anthropic);
    put_key(&body, shape, wrong, keychain::ANTHROPIC)
}

/// The key for the model server nit's own engine calls at its own address (`ai.nit.url`).
async fn compatible_key() -> ApiResult {
    ok(json!({"hasKey": keychain::get(keychain::COMPATIBLE).is_some()}))
}

async fn save_compatible_key(Json(body): Json<Value>) -> ApiResult {
    let (shape, wrong) = key_shape(KeyProvider::Compatible);
    put_key(&body, shape, wrong, keychain::COMPATIBLE)
}

/// How AI runs now, or what is missing (`nit_ai::jobs::decided`): the page says it before you
/// ask, rather than after a job fails to start.
async fn ai_runs() -> ApiResult {
    ok(nit_ai::jobs::decided().await)
}

/// Every `[repo."…".ai]` override that sets something (`GET /settings/repo-ai`).
async fn repo_ai_list() -> ApiResult {
    let loaded = ConfigFile::shared().get();
    let repos: Vec<RepoAiEntry> = loaded
        .config
        .repo
        .iter()
        .filter(|(_, r)| !r.ai.is_empty())
        .map(|(key, r)| RepoAiEntry {
            key: key.clone(),
            ai: r.ai.clone(),
        })
        .collect();
    ok(json!({ "repos": repos }))
}

/// One repository's AI override (`/settings/repo-ai`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RepoAiEntry {
    pub key: String,
    pub ai: RepoAi,
}

/// One login nit may run an agent under (`/settings/accounts`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AccountEntry {
    pub name: String,
    pub agent: AccountAgent,
    /// Whose API a `nit` account's key is for.
    pub provider: KeyProvider,
    pub url: String,
    pub model: String,
    pub folder: String,
    pub sign_in: SignIn,
    /// Who it was set up for, when the agent says.
    pub signed_in_as: Option<String>,
}

/// Every `[accounts]` entry, for the Accounts list in AI & MCP (`GET /settings/accounts`).
async fn accounts_list() -> ApiResult {
    let loaded = ConfigFile::shared().get();
    let accounts: Vec<AccountEntry> = loaded
        .config
        .accounts
        .iter()
        .map(|(name, account)| AccountEntry {
            name: name.clone(),
            agent: account.agent,
            provider: account.key_provider(),
            url: account.url.clone(),
            model: account.model.clone(),
            folder: account.folder.clone(),
            sign_in: account.sign_in,
            signed_in_as: account.signed_in_as.clone(),
        })
        .collect();
    ok(json!({ "accounts": accounts }))
}

/// The account `name` as config.toml has it.
fn account_named(name: &str) -> Option<Account> {
    ConfigFile::shared()
        .get()
        .config
        .accounts
        .get(name)
        .cloned()
}

/// Whether one account's login folder is signed in, and as whom (`GET
/// /settings/accounts/{name}/status`): a process each, so each is asked on its own.
async fn account_status(UrlPath(name): UrlPath<String>) -> ApiResult {
    let account =
        account_named(&name).ok_or_else(|| fail(404, format!("There is no account {name}.")))?;
    ok(nit_ai::jobs::account_status(&AccountUse::of(&name, &account)).await)
}

#[derive(Deserialize)]
struct AccountLogin {
    agent: AccountAgent,
    /// Empty for one nit makes.
    #[serde(default)]
    folder: String,
}

/// `POST /settings/accounts/{name}/sign-in`: signs an account in through the agent's own login
/// and writes its entry once that is done. One there already keeps its agent and folder. It
/// answers when you have finished in the browser; a page that stops waiting stops the login.
async fn sign_in_account<S: Scope>(
    State(s): State<S>,
    UrlPath(name): UrlPath<String>,
    Json(body): Json<AccountLogin>,
) -> ApiResult {
    good_name(&name)?;
    let there = account_named(&name);
    let mut account = there.clone().unwrap_or_else(|| Account {
        agent: body.agent,
        folder: body.folder.trim().to_owned(),
        ..Account::default()
    });
    if account.folder.is_empty() {
        if there.is_some() {
            return Err(fail(
                409,
                format!("{name} is the agent's default login. Sign in with the agent itself."),
            ));
        }
        account.folder = page::own_account_folder(&name)
            .to_string_lossy()
            .into_owned();
    }
    let usage = AccountUse::of(&name, &account);
    if !std::path::Path::new(&usage.folder).is_absolute() {
        return Err(fail(
            400,
            "Give the folder's full path, or start it with ~/.",
        ));
    }
    let now = nit_ai::jobs::account_status(&usage).await;
    let is_expected = account.signed_in_as.is_none() || account.signed_in_as == now.account;
    let status = if now.logged_in && is_expected {
        now
    } else {
        nit_ai::jobs::sign_in(&usage)
            .await
            .map_err(|why| fail(502, why))?
    };
    account.signed_in_as = account.signed_in_as.or(status.account);
    write_account(s.store(), &name, Some(&account))?;
    s.changed();
    accounts_list().await
}

fn good_name(name: &str) -> Result<(), ApiError> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
    if name.is_empty() || !name.chars().all(is_plain) {
        return Err(fail(400, "Name an account with letters, digits, - and _."));
    }
    Ok(())
}

/// Writes the `[accounts]` entry as one change, or removes it.
fn write_account(store: &Store, name: &str, account: Option<&Account>) -> Result<(), ApiError> {
    let at = |leaf: &str| format!("accounts.{name}{leaf}");
    let mut changes = vec![(at(""), Value::Null)];
    if let Some(account) = account {
        changes.push((at(".agent"), json!(account.agent)));
        if account.agent == AccountAgent::Nit {
            changes.push((at(".provider"), json!(account.key_provider())));
        }
        for (leaf, value) in [(".url", &account.url), (".model", &account.model)] {
            if !value.is_empty() {
                changes.push((at(leaf), json!(value)));
            }
        }
        if !account.folder.is_empty() {
            changes.push((at(".folder"), json!(account.folder)));
        }
        if account.sign_in == SignIn::ApiKey {
            changes.push((at(".sign-in"), json!(account.sign_in)));
        }
        if let Some(who) = &account.signed_in_as {
            changes.push((at(".signed-in-as"), json!(who)));
        }
    }
    ConfigFile::shared()
        .set_many(store, &changes)
        .map_err(|e| fail(400, e))
}

#[derive(Deserialize)]
struct AccountSet {
    name: String,
    /// `None` removes the account, and its API key with it.
    account: Option<Account>,
}

/// `PUT /settings/accounts`: writes one `[accounts]` entry as one change, or removes it. An API
/// key comes as `key` beside it and goes to your keychain, never to the file. Answers with the
/// list, as [`accounts_list`].
async fn save_account<S: Scope>(State(s): State<S>, Json(body): Json<Value>) -> ApiResult {
    let AccountSet { name, account } =
        AccountSet::deserialize(&body).map_err(|e| fail(400, e.to_string()))?;
    good_name(&name)?;
    let secret = keychain::account_key(&name);
    if let Some(account) = account.as_ref().filter(|a| a.sign_in == SignIn::ApiKey) {
        let provider = match account.agent {
            AccountAgent::Claude => KeyProvider::Anthropic,
            AccountAgent::Codex => KeyProvider::Openai,
            AccountAgent::Nit => account.key_provider(),
        };
        let (shape, wrong) = key_shape(provider);
        if provider == KeyProvider::Compatible && account.url.trim().is_empty() {
            return Err(fail(400, "Give the server's address."));
        }
        // None is sent when something else of the account changes; a server may want none.
        let is_kept = account_named(&name).is_some() && keychain::get(&secret).is_some();
        if !body["key"].is_null() {
            // First: an account in the file has its key.
            put_key(&body, shape, wrong, &secret)?;
        } else if !is_kept && provider != KeyProvider::Compatible {
            return Err(fail(400, wrong));
        }
    }
    let before = account_named(&name);
    write_account(s.store(), &name, account.as_ref())?;
    if account
        .as_ref()
        .is_none_or(|a| a.sign_in == SignIn::Account)
    {
        keychain::set(&secret, None)
            .map_err(|e| fail(500, format!("Couldn't reach your keychain: {e}")))?;
    }
    if let (Some(before), None) = (before, &account) {
        let own = page::own_account_folder(&name);
        if std::path::Path::new(&before.folder) == own && own.is_dir() {
            nit_ai::jobs::sign_out(&AccountUse::of(&name, &before)).await;
            std::fs::remove_dir_all(&own)
                .map_err(|e| fail(500, format!("{} can't be deleted: {e}", own.display())))?;
        }
    }
    s.changed();
    accounts_list().await
}

#[derive(Deserialize)]
struct RepoAiSet {
    key: String,
    ai: RepoAi,
}

/// `PUT /settings/repo-ai`: writes one repository's `[repo."…".ai]` override, or removes it when
/// the override is empty. Answers with the list, as [`repo_ai_list`].
async fn save_repo_ai<S: Scope>(State(s): State<S>, Json(body): Json<RepoAiSet>) -> ApiResult {
    let key = body.key.trim();
    if key.is_empty() {
        return Err(fail(400, "a repository key is required"));
    }
    // One that is wrong can still be taken out.
    if !body.ai.is_empty() {
        conf::settings::check_scope(key).map_err(|e| fail(400, e))?;
    }
    let file = ConfigFile::shared();
    let now = file
        .get()
        .config
        .repo
        .get(key)
        .map_or_default(|r| r.ai.clone());
    file.set_many(s.store(), &repo_ai_pairs(key, &now, &body.ai))
        .map_err(|e| fail(400, e))?;
    s.changed();
    repo_ai_list().await
}

/// What to write so a repository's AI override is exactly `ai`: each setting it has, and a null
/// for each that `now` has and it doesn't. An empty one removes the table.
fn repo_ai_pairs(key: &str, now: &RepoAi, ai: &RepoAi) -> Vec<(String, Value)> {
    fn leaves(path: &[String], value: &Value, all: &mut BTreeMap<String, Value>) {
        match value {
            Value::Null => {}
            Value::Object(table) => {
                for (name, value) in table {
                    leaves(&[path, std::slice::from_ref(name)].concat(), value, all);
                }
            }
            value => {
                all.insert(conf::schema::dotted(path), value.clone());
            }
        }
    }
    let path = ["repo", key, "ai"].map(str::to_owned);
    if ai.is_empty() {
        return vec![(conf::schema::dotted(&path), Value::Null)];
    }
    let mut pairs = BTreeMap::new();
    leaves(&path, &json!(now), &mut pairs);
    for value in pairs.values_mut() {
        *value = Value::Null;
    }
    leaves(&path, &json!(ai), &mut pairs);
    pairs.into_iter().collect()
}

/// The open review's repository and its effective AI choice (`GET /api/settings/repo`), for
/// Settings → AI to say what this review runs on.
pub async fn repo_now(State(s): State<Shared>) -> ApiResult {
    let origin = s.origin.clone();
    let organization = origin
        .as_deref()
        .and_then(|o| o.rsplit_once('/').map(|(org, _)| org.to_owned()));
    let mut scope = s.repo_scope();
    let effective = nit_ai::jobs::decided_for(Some(&scope)).await;
    let pick = scope.pick.take();
    let ai = ConfigFile::shared()
        .get()
        .config
        .ai_for(&scope)
        .cloned()
        .unwrap_or_default();
    ok(RepoAiNow {
        ai,
        pick,
        repo: s.repo.clone(),
        origin,
        organization,
        folder: Some(s.main_root.display().to_string()),
        effective,
    })
}

#[derive(Deserialize)]
pub(super) struct AiPick {
    ai: RepoAi,
}

/// `PUT /api/settings/repo`: what runs AI in this one review, over the saved choices; one that sets
/// nothing goes back to them. Answers as [`repo_now`].
pub(super) async fn pick_ai(State(s): State<Shared>, Json(body): Json<AiPick>) -> ApiResult {
    if let Some(name) = body.ai.account.as_deref() {
        account_named(name).ok_or_else(|| fail(404, format!("There is no account {name}.")))?;
    }
    s.pick_ai(&body.ai).map_err(internal)?;
    repo_now(State(s)).await
}

/// One review's repository and its effective AI (`/api/settings/repo`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RepoAiNow {
    pub repo: String,
    pub origin: Option<String>,
    pub organization: Option<String>,
    pub folder: Option<String>,
    /// What the narrowest saved scope sets over `[ai]` here.
    pub ai: RepoAi,
    /// What was picked for this review alone, over `ai`.
    pub pick: Option<RepoAi>,
    pub effective: nit_app::types::AiRuns,
}

/// The GitHub account nit uses at the scope's host; null with no host (a repository with no
/// GitHub remote).
async fn github_account<S: Scope>(State(s): State<S>, Query(q): Params) -> ApiResult {
    match s.host(&q).await {
        Some(host) => ok(github::read::account(&host).await),
        None => ok(Value::Null),
    }
}

/// Saves (or, with null, removes) the GitHub token nit uses at the scope's host, and answers
/// with the account. Every open review signs in again with it.
async fn save_github_token<S: Scope>(
    State(s): State<S>,
    Query(q): Params,
    Json(body): Json<Value>,
) -> ApiResult {
    let host = s
        .host(&q)
        .await
        .ok_or_else(|| fail(400, "This repo has no origin remote on GitHub."))?;
    let token =
        secret_in(&body, "token", r"^(ghp_|github_pat_|gho_|ghu_)\w{20,}$").map_err(|()| {
            fail(
                400,
                "That isn't a GitHub token (they start with ghp_ or github_pat_).",
            )
        })?;
    github::api::save_token(&host, token.as_deref())
        .map_err(|e| fail(500, format!("Couldn't reach your keychain: {e}")))?;
    ok(github::read::account(&host).await)
}

async fn commands<S: Scope>(State(s): State<S>) -> ApiResult {
    ok(config::command_settings(ConfigFile::shared(), s.root()).await)
}

/// Saves your editor and checkout commands into config.toml, and answers with them as the
/// review's repository sees them (yours alone without one).
async fn save_commands<S: Scope>(State(s): State<S>, Json(body): Json<Value>) -> ApiResult {
    let mut patch = serde_json::Map::new();
    for k in ["checkout", "editor"] {
        if let Some(v) = body.get(k) {
            let fine = v.is_null() || v.as_str().is_some_and(|v| v.len() <= 2000);
            if !fine {
                return Err(fail(400, format!("invalid {k}")));
            }
            patch.insert(k.into(), v.clone());
        }
    }
    config::save_user_commands(ConfigFile::shared(), s.store(), &patch)
        .map_err(|e| fail(400, e))?;
    ok(config::command_settings(ConfigFile::shared(), s.root()).await)
}

/// What Settings' other agent lets you choose (its models, how hard it thinks), asked of the
/// agent itself, started in the review's checkout or your home folder. Locked is 402, as for a
/// job. `?agent=&command=` ask of an agent not saved yet.
async fn agent_choices<S: Scope>(State(s): State<S>, Query(q): Params) -> ApiResult {
    let shown = q
        .get("agent")
        .map(|agent| (agent.as_str(), q.get("command").map_or("", String::as_str)));
    let home = home();
    let asked = nit_ai::jobs::agent_choices(s.license(), s.root().unwrap_or(&home), shown).await;
    agent_answer(asked.map(|choices| AgentChoices { choices }))
}

/// What the chosen agent offers (`/api/agents/choices`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct AgentChoices {
    choices: Vec<nit_agents::acp::Choice>,
}

/// The models Settings → AI lists for `?source=`: a provider's own list on its saved key (or on
/// `?account=`'s), or what an agent says it offers.
async fn models<S: Scope>(State(s): State<S>, Query(q): Params) -> ApiResult {
    let source = q.get("source").map_or("", String::as_str);
    let account = match q.get("account") {
        Some(name) => {
            let account = account_named(name)
                .ok_or_else(|| fail(404, format!("There is no account {name}.")))?;
            Some(AccountUse::of(name, &account))
        }
        None => None,
    };
    let asked = nit_ai::jobs::models(s.license(), source, account.as_ref()).await;
    agent_answer(asked.map(|listing| Models {
        models: listing.models,
        origin: listing.origin,
    }))
}

/// The models a source offers (`/api/ai/models`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct Models {
    models: Vec<nit_agents::Model>,
    /// Set to `"models.dev"` when the catalog answered instead of the source's own list.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    origin: Option<String>,
}

/// The compatible providers models.dev lists, for Settings to offer as presets.
async fn providers() -> ApiResult {
    let asked = nit_ai::jobs::providers()
        .await
        .map(|providers| AiProviders {
            providers: providers.into_iter().map(ProviderPreset::from).collect(),
        });
    match asked {
        Ok(answer) => ok(Asked::Answer(answer)),
        Err(error) => ok(Asked::<AiProviders>::Failed { error }),
    }
}

/// The compatible providers Settings can prefill (`/api/ai/providers`).
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct AiProviders {
    providers: Vec<ProviderPreset>,
}

/// A compatible provider preset from models.dev.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(super) struct ProviderPreset {
    /// Its id in models.dev.
    id: String,
    /// Its display name.
    name: String,
    /// Its OpenAI-compatible API base URL.
    api: String,
    /// The environment variables its SDK reads the key from.
    env: Vec<String>,
}

impl From<nit_ai::jobs::ProviderPreset> for ProviderPreset {
    fn from(preset: nit_ai::jobs::ProviderPreset) -> Self {
        Self {
            id: preset.id,
            name: preset.name,
            api: preset.api,
            env: preset.env,
        }
    }
}

/// An agent's answer, or why it couldn't give one: the agent's state, not a failed request.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(untagged)]
pub(super) enum Asked<T> {
    Answer(T),
    Failed { error: String },
}

/// An agent's answer as [`Asked`]; locked AI is 402.
fn agent_answer<T: serde::Serialize>(asked: Result<T, NotStarted>) -> ApiResult {
    match asked {
        Ok(answer) => ok(Asked::Answer(answer)),
        Err(NotStarted::Other(error)) => ok(Asked::<T>::Failed { error }),
        Err(locked @ NotStarted::Locked(_)) => not_started(locked),
    }
}

pub(super) async fn open_in_editor(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    let Some(path) = body["path"].as_str().filter(|p| s.valid_path(p)) else {
        return Err(fail(400, "invalid path"));
    };
    let line = body["line"]
        .as_u64()
        .filter(|l| *l > 0)
        .and_then(|l| u32::try_from(l).ok())
        .unwrap_or(1);
    let file = git::safe_path(&s.root, path).map_err(|e| fail(400, e.to_string()))?;
    let ran = config::open_in_editor(&s.root, &file, line)
        .await
        .map_err(|e| fail(500, e))?;
    ok(json!({"ran": ran}))
}

/// Shows a file or folder of the review in the system's file manager: selected in Finder on a
/// Mac, its folder opened elsewhere. One the change removed shows the nearest folder that exists.
pub(super) async fn reveal(State(s): State<Shared>, Json(body): Json<Value>) -> ApiResult {
    let Some(path) = body["path"].as_str().filter(|p| s.valid_path(p)) else {
        return Err(fail(400, "invalid path"));
    };
    let asked = git::safe_path(&s.root, path).map_err(|e| fail(400, e.to_string()))?;
    let there = asked
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(&s.root)
        .to_path_buf();
    crate::opener::reveal(&there)
        .map_err(|e| fail(500, format!("Couldn't open the file manager: {e}")))?;
    ok(json!({"ok": true}))
}

/// `PUT /settings/theme`: the theme every review shares, whole.
async fn save_theme<S: Scope>(State(s): State<S>, Json(body): Json<Value>) -> ApiResult {
    save_shared(s.store(), &json!({ "theme": body["theme"] }))?;
    s.changed();
    ok(json!({"ok": true}))
}

/// `PATCH /settings/layout`: the fields of the layout sent; the rest keep their values.
async fn save_layout<S: Scope>(State(s): State<S>, Json(body): Json<Value>) -> ApiResult {
    save_shared(s.store(), &json!({ "layout": body }))?;
    s.changed();
    ok(json!({"ok": true}))
}

/// Saves the settings every review shares (the theme, the layout), from a review or from the
/// Launchpad, which has no review: each review sees the change within a second
/// (`watch_settings`).
///
/// # Errors
/// A body that isn't settings, or one that can't be saved.
fn save_shared(store: &Store, body: &Value) -> ApiResult {
    // User settings shared by every review: the theme and the panel layout.
    let keys: Vec<&str> = ["theme", "layout"]
        .into_iter()
        .filter(|k| body.get(k).is_some())
        .collect();
    if keys.is_empty()
        || keys
            .iter()
            .any(|k| !body[k].is_object() && !body[k].is_array())
    {
        return Err(fail(400, "invalid body"));
    }
    if body.to_string().len() > 64_000 {
        return Err(fail(413, "too large"));
    }
    // The theme's mode and names and the diff's layout are settings, in config.toml; the rest
    // (the theme's computed colours, panel widths) stays in the database.
    let mut pairs = conf::page::theme_patch(&body["theme"]);
    if let Some(style) = body["layout"].get("style").filter(|v| v.is_string()) {
        pairs.push(("diff.layout", style.clone()));
    }
    conf::page::set_all(ConfigFile::shared(), store, &pairs).map_err(|e| fail(400, e))?;
    for k in keys {
        let mut value = body[k].clone();
        // A tab sends only the layout it changed: what it leaves out stays as another tab saved it.
        if let (Value::Object(saved), Value::Object(changed)) = (store.setting(k), &value) {
            if k == "layout" {
                let mut merged = saved;
                merged.extend(changed.clone());
                value = Value::Object(merged);
            }
        }
        store.set_setting(k, &value).map_err(internal)?;
    }
    ok(json!({"ok": true}))
}

/// Checks the shared settings and config.toml for a change made elsewhere (another review,
/// another nit, your editor), until the review closes. A change to config.toml wakes the review
/// at once through the OS's file watch; the database is checked once a second while a page is
/// visible, and every ten seconds when hidden.
pub fn watch_settings(s: Weak<AppState>) {
    tokio::spawn(async move {
        let Some(mut version) = s.upgrade().map(|s| s.store.data_version()) else {
            return;
        };
        let file = ConfigFile::shared();
        let mut read = file.generation();
        let (said, mut changed) = tokio::sync::mpsc::unbounded_channel();
        // Kept alive even if the file watch could not start, so `changed.recv()` just waits.
        let _keep = said.clone();
        let _watching = watch_config(file.path(), said);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut hidden = 0u8;
        loop {
            let woke = tokio::select! {
                _ = tick.tick() => false,
                event = changed.recv() => event.is_some(),
            };
            let Some(s) = s.upgrade() else { return };
            // A review nobody is looking at checks for outside changes far less often, unless
            // config.toml itself changed.
            if !woke && s.watched.visible.load(Ordering::SeqCst) == 0 {
                hidden = hidden.wrapping_add(1);
                if hidden < 10 {
                    continue;
                }
            }
            hidden = 0;
            file.refresh();
            let (now, now_read) = (s.store.data_version(), file.generation());
            if now_read != read {
                s.publish(&LiveEvent::Config);
                // Viewed files may be synced from now on.
                if s.watched.visible.load(Ordering::SeqCst) > 0 {
                    super::marks::sync(&s, true);
                }
            }
            if now != version || now_read != read {
                (version, read) = (now, now_read);
                s.push_settings();
            }
        }
    });
}

/// Watches the folder holding config.toml, so an editor or another nit saving it wakes the review
/// at once. The folder is watched rather than the file because saving replaces the file.
fn watch_config(
    path: &Path,
    said: tokio::sync::mpsc::UnboundedSender<()>,
) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher};
    let folder = path.parent()?;
    let _ = std::fs::create_dir_all(folder);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            if matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            ) {
                let _ = said.send(());
            }
        }
    })
    .ok()?;
    watcher.watch(folder, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nit_app::license::Locked;

    #[tokio::test]
    async fn locked_agent_choices_are_a_402_problem_like_a_job_and_an_agent_that_failed_is_200() {
        let Err(locked) = agent_answer::<Models>(Err(NotStarted::Locked(Locked::KeyInvalid)))
        else {
            panic!("a locked ask is refused")
        };
        let locked = axum::response::IntoResponse::into_response(locked);
        assert_eq!(locked.status(), axum::http::StatusCode::PAYMENT_REQUIRED);
        let body = axum::body::to_bytes(locked.into_body(), 10_000)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["locked"]["locked"], "key-invalid");
        let Ok(failed) = agent_answer::<Models>(Err(NotStarted::Other("no agent chosen".into())))
        else {
            panic!("an agent that didn't answer is its state")
        };
        assert_eq!(failed.status(), axum::http::StatusCode::OK);
    }

    #[test]
    fn a_scope_is_a_repository_or_an_organization_with_its_host_or_a_folder_that_is_there() {
        let check = conf::settings::check_scope;
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().display().to_string();
        for key in [
            "github.com/acme/shop",
            "github.com/acme",
            "gitlab.com/a/b/c",
            "~",
            &there,
        ] {
            assert_eq!(check(key), Ok(()), "{key}");
        }
        let gone = format!("{there}/gone");
        for key in ["acme/shop", "acme", "github.com/", "github.com/a b", &gone] {
            assert!(check(key).is_err(), "{key}");
        }
    }

    /// The chosen agent's choices, or why it couldn't be asked: one object, with one of the two.
    #[test]
    fn saving_an_override_takes_out_what_the_last_one_set() {
        let of = |v| serde_json::from_value::<RepoAi>(v).unwrap();
        let codex = of(json!({ "reviewer": "codex", "codex": { "model": "o5" } }));
        let work = of(json!({ "account": "work" }));
        let key = |leaf| format!("repo.\"github.com/acme\".ai{leaf}");
        assert_eq!(
            repo_ai_pairs("github.com/acme", &codex, &work),
            [
                (key(".account"), json!("work")),
                (key(".codex.model"), Value::Null),
                (key(".reviewer"), Value::Null),
            ]
        );
        assert_eq!(
            repo_ai_pairs("github.com/acme", &work, &RepoAi::default()),
            [(key(""), Value::Null)]
        );
    }

    #[test]
    fn an_agent_answer_is_the_answer_or_the_error() {
        let asked = Asked::Answer(AgentChoices {
            choices: Vec::new(),
        });
        assert_eq!(json!(asked), json!({"choices": []}));
        let model = nit_agents::Model {
            id: "m".into(),
            name: "M".into(),
        };
        let listed = Asked::Answer(Models {
            models: vec![model],
            origin: None,
        });
        assert_eq!(json!(listed), json!({"models": [{"id": "m", "name": "M"}]}));
        let listed = Asked::Answer(Models {
            models: Vec::new(),
            origin: Some("models.dev".into()),
        });
        assert_eq!(json!(listed), json!({"models": [], "origin": "models.dev"}));
        let presets = Asked::Answer(AiProviders {
            providers: vec![ProviderPreset {
                id: "openrouter".into(),
                name: "OpenRouter".into(),
                api: "https://openrouter.ai/api/v1".into(),
                env: vec!["OPENROUTER_API_KEY".into()],
            }],
        });
        assert_eq!(
            json!(presets),
            json!({"providers": [{
                "id": "openrouter",
                "name": "OpenRouter",
                "api": "https://openrouter.ai/api/v1",
                "env": ["OPENROUTER_API_KEY"]
            }]})
        );
        let failed = Asked::<Models>::Failed {
            error: "no agent chosen".into(),
        };
        assert_eq!(json!(failed), json!({"error": "no agent chosen"}));
    }
}
