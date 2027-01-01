//! The settings as the page reads and writes them: the list Settings shows, and the page's
//! older shapes (`Prefs`, the saved theme and layout) as views of the keys.

use serde::Serialize;
use serde_json::{json, Map, Value};

use super::file::{ConfigFile, Loaded, Problem};
use super::schema::{dotted, fixed_leaves, get_at, schema, schema_at, undotted};
use super::settings::{
    Account, AccountAgent, ClaudeEffort, CodexEffort, Config, RepoScope, Reviewer, SignIn,
};
use crate::store::Store;
use crate::term;
use crate::types::{Auth, KeyProvider, Prefs};

/// Every setting for the page, in the schema's order: its key, group, kind, allowed values,
/// default, description, value, whether it's changed, where it's from, and its problem. The keys
/// and this repository's table are listed by what's in them.
#[must_use]
pub fn entries(loaded: &Loaded, repo: Option<&str>) -> Vec<Setting> {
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
            // A map's entry (an action's keys) has its map's description.
            let doc = node.get("description").cloned().or_else(|| {
                schema_at(schema, &path[..path.len() - 1])?
                    .get("description")
                    .cloned()
            });
            let bound = |name: &str| node.get(name).and_then(Value::as_number).cloned();
            Setting {
                group: path[0].clone(),
                value_type: ValueType::of(&node).unwrap_or(ValueType::String),
                values: node.get("enum").and_then(Value::as_array).cloned(),
                minimum: bound("minimum"),
                maximum: bound("maximum"),
                max_length: bound("maxLength"),
                // A doc comment's line breaks are wrapping, not meaning: one line for a tooltip.
                doc: doc
                    .as_ref()
                    .and_then(Value::as_str)
                    .map_or_default(|d| d.split_whitespace().collect::<Vec<_>>().join(" ")),
                changed: now != default,
                default,
                value: now,
                from: if loaded.present.contains(&key) {
                    Source::User
                } else {
                    Source::Default
                },
                error: loaded
                    .problems
                    .iter()
                    .find(|p| p.key == key)
                    .map(|p| p.message.clone()),
                key,
            }
        })
        .collect()
}

/// A setting as Settings lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfigSetting")
)]
pub struct Setting {
    pub key: String,
    /// The table it is in: `diff`, `ai`, `keys`.
    pub group: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    /// What an `enum` can be.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(type = "Array<unknown>", optional))]
    pub values: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(as = "Option<f64>", optional))]
    pub minimum: Option<serde_json::Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(as = "Option<f64>", optional))]
    pub maximum: Option<serde_json::Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(as = "Option<f64>", optional))]
    pub max_length: Option<serde_json::Number>,
    #[cfg_attr(any(test, feature = "testing"), ts(type = "unknown"))]
    pub default: Value,
    pub doc: String,
    #[cfg_attr(any(test, feature = "testing"), ts(type = "unknown"))]
    pub value: Value,
    /// The value differs from the default.
    pub changed: bool,
    pub from: Source,
    /// What is wrong with the value written in the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "testing"), ts(optional))]
    pub error: Option<String>,
}

/// The kind of value a setting takes, as Settings draws its control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfigValueType")
)]
pub enum ValueType {
    Boolean,
    Number,
    Integer,
    String,
    Enum,
    Array,
}

impl ValueType {
    /// The schema node's type; none when it is one Settings can't show. A node with no type of
    /// its own is text.
    #[must_use]
    pub fn of(node: &Value) -> Option<Self> {
        if node.get("enum").is_some() {
            return Some(Self::Enum);
        }
        match node.get("type").and_then(Value::as_str) {
            None | Some("string") => Some(Self::String),
            Some("boolean") => Some(Self::Boolean),
            Some("number") => Some(Self::Number),
            Some("integer") => Some(Self::Integer),
            Some("array") => Some(Self::Array),
            Some(_) => None,
        }
    }
}

/// Where a setting's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfigSource")
)]
pub enum Source {
    /// The key is written in the file.
    User,
    Default,
}

/// One key's entry, as the list has it.
#[must_use]
pub fn entry(file: &ConfigFile, repo: Option<&str>, key: &str) -> Option<Setting> {
    let key = dotted(&undotted(key)?);
    entries(&file.get(), repo)
        .into_iter()
        .find(|e| e.key == key)
}

/// GET /api/config's body: config.toml's place, its problems and every setting.
#[derive(Debug, Serialize)]
#[cfg_attr(
    any(test, feature = "testing"),
    derive(ts_rs::TS),
    ts(rename = "ConfigListing")
)]
pub struct Listing {
    pub file: String,
    pub problems: Vec<Problem>,
    pub entries: Vec<Setting>,
}

#[must_use]
pub fn listing(file: &ConfigFile, repo: Option<&str>) -> Listing {
    let loaded = file.get();
    Listing {
        file: term::tilde(file.path()),
        problems: loaded.problems.clone(),
        entries: entries(&loaded, repo),
    }
}

// ---------- the page's older shapes, read from and written to the config

/// Each field of the page's `Prefs` and the key it is.
pub(super) const PREFS: &[(&str, &str)] = &[
    ("fontSize", "appearance.code-size"),
    ("codeFont", "appearance.code-font"),
    ("wrap", "appearance.wrap"),
    ("focus", "appearance.focus"),
    ("colorVision", "appearance.color-vision"),
    ("reduceMotion", "appearance.reduce-motion"),
    ("indicators", "diff.line-markers"),
    ("inlineChanges", "diff.inline-changes"),
    ("minimap", "diff.minimap"),
    ("stickyScroll", "diff.sticky-scroll"),
    ("blame", "diff.blame"),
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
    ("aiAccount", "ai.account"),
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
    ("securitySeverity", "security.severity"),
];

/// The `Prefs` fields `prefs` sets from the config's own types rather than through `PREFS`.
const TYPED: [&str; 4] = ["reviewer", "nitProvider", "auth", "codexAuth"];

/// Values the page spells differently, per field: (page, file).
fn spellings(field: &str) -> &'static [(&'static str, &'static str)] {
    match field {
        "inlineChanges" => &[("word", "words"), ("char", "chars"), ("none", "off")],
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

/// The preferences now, from config.toml over the defaults.
#[must_use]
pub fn prefs_now() -> Prefs {
    prefs(&ConfigFile::shared().get().config)
}

/// The preferences for the repository `scope`, with the `[repo."…".ai]` override for it laid
/// over the global `[ai]`.
#[must_use]
pub fn prefs_for(config: &Config, scope: Option<&RepoScope>) -> Prefs {
    let mut p = prefs(config);
    let ai = scope.and_then(|scope| config.ai_for(scope));
    if let Ok(Some((_, account))) = config.account(scope) {
        account_over(&mut p, account);
    }
    let Some(ai) = ai else {
        return p;
    };
    if let Some(reviewer) = ai.reviewer.filter(|_| ai.account.is_none()) {
        p.reviewer = reviewer;
    }
    if let Some(claude) = &ai.claude {
        if let Some(sign_in) = claude.sign_in.filter(|_| ai.account.is_none()) {
            p.auth = sign_in.into();
        }
        if let Some(model) = &claude.model {
            p.model.clone_from(model);
        }
        if let Some(effort) = claude.effort {
            claude_effort(effort).clone_into(&mut p.effort);
        }
    }
    if let Some(codex) = &ai.codex {
        if let Some(sign_in) = codex.sign_in.filter(|_| ai.account.is_none()) {
            p.codex_auth = sign_in.into();
        }
        if let Some(model) = &codex.model {
            p.codex_model.clone_from(model);
        }
        if let Some(effort) = codex.effort {
            codex_effort(effort).clone_into(&mut p.codex_effort);
        }
    }
    if let Some(nit) = &ai.nit {
        if let Some(provider) = nit.provider.filter(|_| ai.account.is_none()) {
            p.nit_provider = provider.into();
        }
        if let Some(model) = &nit.model {
            p.nit_model.clone_from(model);
        }
        if let Some(url) = nit.url.as_ref().filter(|_| ai.account.is_none()) {
            p.nit_url.clone_from(url);
        }
        if let Some(effort) = nit.effort {
            claude_effort(effort).clone_into(&mut p.nit_effort);
        }
    }
    if let Some(acp) = &ai.acp {
        if let Some(agent) = &acp.agent {
            p.acp_agent.clone_from(agent);
        }
        if let Some(command) = &acp.command {
            p.acp_command.clone_from(command);
        }
        if let Some(model) = &acp.model {
            p.acp_model.clone_from(model);
        }
        if let Some(effort) = &acp.effort {
            p.acp_effort.clone_from(effort);
        }
    }
    p
}

/// Lays `account` over `p`: it says the agent, how it signs in and its model, whatever `[ai]` says.
fn account_over(p: &mut Prefs, account: &Account) {
    let model = Some(&account.model).filter(|m| !m.is_empty());
    match account.agent {
        AccountAgent::Claude => {
            p.reviewer = Reviewer::Claude;
            p.auth = account.sign_in.into();
            if let Some(model) = model {
                p.model.clone_from(model);
            }
        }
        AccountAgent::Codex => {
            p.reviewer = Reviewer::Codex;
            p.codex_auth = account.sign_in.into();
            if let Some(model) = model {
                p.codex_model.clone_from(model);
            }
        }
        // Even when empty: `ai.nit.model` may be another provider's name for one.
        AccountAgent::Nit => {
            p.reviewer = Reviewer::Nit;
            p.nit_provider = Some(account.key_provider());
            p.nit_url.clone_from(&account.url);
            p.nit_model.clone_from(&account.model);
        }
    }
}

/// A Claude effort as config.toml spells it, so `Prefs.effort`'s `"default"` and empty words
/// are kept.
fn claude_effort(effort: ClaudeEffort) -> &'static str {
    match effort {
        ClaudeEffort::Default => "default",
        ClaudeEffort::Low => "low",
        ClaudeEffort::Medium => "medium",
        ClaudeEffort::High => "high",
        ClaudeEffort::Xhigh => "xhigh",
        ClaudeEffort::Max => "max",
    }
}

/// A Codex effort as config.toml spells it.
fn codex_effort(effort: CodexEffort) -> &'static str {
    match effort {
        CodexEffort::Default => "default",
        CodexEffort::Low => "low",
        CodexEffort::Medium => "medium",
        CodexEffort::High => "high",
        CodexEffort::Xhigh => "xhigh",
    }
}

/// The preferences now, for the repository `scope`.
#[must_use]
pub fn prefs_now_for(scope: Option<&RepoScope>) -> Prefs {
    prefs_for(&ConfigFile::shared().get().config, scope)
}

/// The account `scope` names, resolved: its agent, its login folder (`~` expanded, empty left
/// empty for the agent's default), how it signs in, and who nit signed it in as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountUse {
    pub name: String,
    pub agent: AccountAgent,
    pub provider: KeyProvider,
    pub url: String,
    pub folder: String,
    pub sign_in: SignIn,
    pub signed_in_as: Option<String>,
}

/// The account AI runs on for `scope`, or everywhere with no scope; `None` when none is named.
///
/// # Errors
/// As [`Config::account`].
pub fn account_home(scope: Option<&RepoScope>) -> Result<Option<AccountUse>, String> {
    let loaded = ConfigFile::shared().get();
    let Some((name, account)) = loaded.config.account(scope)? else {
        return Ok(None);
    };
    Ok(Some(AccountUse::of(name, account)))
}

impl AccountUse {
    #[must_use]
    pub fn of(name: &str, account: &Account) -> Self {
        let home = crate::store::home();
        let folder = match account.folder.strip_prefix('~') {
            Some("") => home.to_string_lossy().into_owned(),
            Some(rest) if rest.starts_with('/') => {
                home.join(&rest[1..]).to_string_lossy().into_owned()
            }
            _ => account.folder.clone(),
        };
        Self {
            name: name.to_owned(),
            agent: account.agent,
            provider: account.key_provider(),
            url: account.url.clone(),
            folder,
            // nit's own engine has no login: only a key.
            sign_in: match account.agent {
                AccountAgent::Nit => SignIn::ApiKey,
                _ => account.sign_in,
            },
            signed_in_as: account.signed_in_as.clone(),
        }
    }
}

/// The login folder nit makes for the account `name`, when you give none.
#[must_use]
pub fn own_account_folder(name: &str) -> std::path::PathBuf {
    crate::store::data_dir().join("accounts").join(name)
}

/// The page's `Prefs`, from the config.
#[must_use]
pub fn prefs(config: &Config) -> Prefs {
    let ai = &config.ai;
    let typed = Prefs {
        reviewer: ai.reviewer,
        nit_provider: ai.nit.provider.into(),
        auth: ai.claude.sign_in.into(),
        codex_auth: ai.codex.sign_in.into(),
        ..Prefs::default()
    };
    prefs_over(typed, &serde_json::to_value(config).unwrap_or_default())
}

/// `base` with the rest of the fields `PREFS` lists read from the config's JSON. A value
/// `Prefs` can't take keeps its field at `base`'s value, and says so; the others are read.
pub(super) fn prefs_over(base: Prefs, file: &Value) -> Prefs {
    let Ok(Value::Object(defaults)) = serde_json::to_value(&base) else {
        return base;
    };
    let read: Vec<(&str, &str, Value)> = PREFS
        .iter()
        .filter(|(field, _)| !TYPED.contains(field))
        .filter_map(|(field, key)| {
            let v = get_at(file, &undotted(key)?)?;
            Some((*field, *key, respell(field, v, false)))
        })
        .collect();
    let mut all = defaults.clone();
    all.extend(
        read.iter()
            .map(|(field, _, v)| ((*field).to_owned(), v.clone())),
    );
    if let Some(p) = as_prefs(&all) {
        return p;
    }
    let mut kept = defaults;
    for (field, key, v) in read {
        let before = kept.insert(field.to_owned(), v);
        if as_prefs(&kept).is_none() {
            term::warn(&format!(
                "Settings can't show {key} = {}; it shows the default",
                kept[field]
            ));
            if let Some(before) = before {
                kept.insert(field.to_owned(), before);
            }
        }
    }
    as_prefs(&kept).unwrap_or(base)
}

fn as_prefs(fields: &Map<String, Value>) -> Option<Prefs> {
    serde_json::from_value(Value::Object(fields.clone())).ok()
}

/// The page's prefs patch as config keys and values; unknown fields are dropped.
#[must_use]
pub fn prefs_patch(patch: &Value) -> Vec<(&'static str, Value)> {
    PREFS
        .iter()
        .filter_map(|(field, key)| {
            let v = patch.get(*field)?;
            let v = match *field {
                "codexModel" | "acpAgent" | "acpCommand" => v
                    .as_str()
                    .map_or_else(|| v.clone(), |s| Value::from(s.trim())),
                "auth" | "codexAuth" => serde_json::from_value::<Auth>(v.clone())
                    .ok()
                    .and_then(|auth| serde_json::to_value::<SignIn>(auth.into()).ok())
                    .unwrap_or_else(|| v.clone()),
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

/// Writes `pairs` into the config as one change; a value that's unchanged isn't written, so
/// what you wrote by hand there stays as you wrote it. All or nothing.
///
/// # Errors
/// The first key that can't be written, and why.
pub fn set_all(file: &ConfigFile, store: &Store, pairs: &[(&str, Value)]) -> Result<(), String> {
    let now = serde_json::to_value(&file.get().config).unwrap_or_default();
    let changed: Vec<(String, Value)> = pairs
        .iter()
        .filter(|(key, v)| {
            let was = undotted(key).and_then(|p| get_at(&now, &p).cloned());
            was.as_ref() != Some(v) && !(v.is_null() && was.is_none())
        })
        .map(|(key, v)| ((*key).to_owned(), v.clone()))
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    file.set_many(store, &changed)
}
