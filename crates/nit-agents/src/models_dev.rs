//! The models.dev catalog: every provider and model it lists, fetched once and kept for a day.
//! Settings falls back to it when a provider can't list its own models, and offers its compatible
//! providers as presets.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;

use crate::Model;

/// Where the catalog lives.
const URL: &str = "https://models.dev/api.json";
/// How long a fetched catalog is fresh.
const TTL: Duration = Duration::from_hours(24);
/// How long one fetch may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// One provider in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    /// Its id in models.dev, such as `anthropic` or `openai`.
    pub id: String,
    /// Its display name.
    pub name: String,
    /// Its API base URL, when it has one.
    pub api: Option<String>,
    /// Environment variables its SDK reads the key from.
    pub env: Vec<String>,
    /// Whether nit can call it as an OpenAI-compatible API.
    pub compatible: bool,
    /// Its models, sorted by name.
    pub models: Vec<Model>,
}

/// The parsed models.dev catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// Every provider, sorted by name.
    pub providers: Vec<Provider>,
}

impl Catalog {
    /// Parses the catalog JSON. Providers and models are sorted by lowercase name.
    ///
    /// # Errors
    /// When the JSON isn't an object of providers.
    pub fn parse(json: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json)
            .map_err(|_| "models.dev sent an unreadable catalog.".to_owned())?;
        let Some(root) = value.as_object() else {
            return Err("models.dev sent a catalog that isn't an object.".into());
        };
        let mut providers: Vec<Provider> = root
            .iter()
            .filter_map(|(key, raw)| parse_provider(key, raw))
            .collect();
        providers.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        for provider in &mut providers {
            provider.models.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        Ok(Self { providers })
    }

    /// The provider with this id.
    #[must_use]
    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// The provider whose API base URL matches `base`, ignoring case and a trailing slash.
    #[must_use]
    pub fn provider_by_base(&self, base: &str) -> Option<&Provider> {
        let base = normalize_url(base);
        if base.is_empty() {
            return None;
        }
        self.providers.iter().find(|p| {
            p.api
                .as_deref()
                .is_some_and(|api| !is_templated(api) && normalize_url(api) == base)
        })
    }

    /// The compatible providers that aren't one of nit's own three sources, sorted by name.
    #[must_use]
    pub fn presets(&self) -> Vec<&Provider> {
        self.providers
            .iter()
            .filter(|p| {
                p.compatible && !matches!(p.id.as_str(), "anthropic" | "openai" | "compatible")
            })
            .collect()
    }
}

fn parse_provider(key: &str, raw: &Value) -> Option<Provider> {
    if !raw.is_object() {
        return None;
    }
    let id = non_empty(raw["id"].as_str()).unwrap_or(key).to_owned();
    let name = non_empty(raw["name"].as_str()).unwrap_or(&id).to_owned();
    let api = non_empty(raw["api"].as_str()).map(str::to_owned);
    let env: Vec<String> = raw["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let compatible = api.as_deref().is_some_and(is_callable_url) && npm_matches(&raw["npm"]);
    let mut models: Vec<Model> = raw["models"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(model_key, model)| parse_model(model_key, model))
        .collect();
    models.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Some(Provider {
        id,
        name,
        api,
        env,
        compatible,
        models,
    })
}

fn parse_model(key: &str, raw: &Value) -> Option<Model> {
    if raw["tool_call"] == Value::Bool(false) {
        return None;
    }
    if matches!(raw["status"].as_str(), Some("deprecated" | "retired")) {
        return None;
    }
    let id = non_empty(raw["id"].as_str()).unwrap_or(key).to_owned();
    let name = non_empty(raw["name"].as_str()).unwrap_or(key).to_owned();
    Some(Model { id, name })
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

fn is_templated(api: &str) -> bool {
    api.contains('{') || api.contains('}')
}

fn is_callable_url(api: &str) -> bool {
    let api = api.trim();
    let lower = api.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !is_templated(api)
        && !api.chars().any(char::is_whitespace)
}

fn npm_matches(npm: &Value) -> bool {
    let matches_one = |name: &str| {
        let name = name.to_lowercase();
        name.contains("openai") || name.contains("openrouter") || name.contains("azure")
    };
    match npm {
        Value::String(name) => matches_one(name),
        Value::Array(names) => names.iter().filter_map(Value::as_str).any(matches_one),
        _ => false,
    }
}

fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

struct Held {
    catalog: Catalog,
    fetched: Instant,
}

static CACHE: LazyLock<Mutex<Option<Held>>> = LazyLock::new(|| Mutex::new(None));

/// The catalog, fetched from models.dev when none is held or the held one is a day old. A failed
/// refresh keeps returning the stale catalog; with nothing cached it is an error.
///
/// # Errors
/// In words for the page when models.dev can't be reached and nothing is cached yet.
pub async fn catalog() -> Result<Catalog, String> {
    let mut held = CACHE.lock().await;
    if let Some(current) = held.as_ref() {
        if current.fetched.elapsed() < TTL {
            return Ok(current.catalog.clone());
        }
    }
    match fetch().await {
        Ok(catalog) => {
            *held = Some(Held {
                catalog: catalog.clone(),
                fetched: Instant::now(),
            });
            Ok(catalog)
        }
        Err(error) => match held.as_ref() {
            Some(stale) => Ok(stale.catalog.clone()),
            None => Err(error),
        },
    }
}

async fn fetch() -> Result<Catalog, String> {
    let answer = reqwest::Client::new()
        .get(URL)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| "Couldn't reach models.dev.".to_owned())?;
    let status = answer.status();
    if !status.is_success() {
        return Err(format!("models.dev didn't send its catalog ({status})."));
    }
    let body = answer
        .text()
        .await
        .map_err(|_| "models.dev didn't send its catalog.".to_owned())?;
    Catalog::parse(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "openai": {
            "id": "openai",
            "name": "OpenAI",
            "api": "https://api.openai.com/v1",
            "env": ["OPENAI_API_KEY"],
            "npm": "@ai-sdk/openai",
            "models": {
                "zeta": {"id": "gpt-zeta", "name": "Zeta", "tool_call": true},
                "alpha": {"id": "gpt-alpha", "name": "Alpha"},
                "no-tools": {"id": "gpt-chat", "name": "Chat", "tool_call": false},
                "old": {"id": "gpt-old", "name": "Old", "status": "deprecated"},
                "gone": {"id": "gpt-gone", "name": "Gone", "status": "retired"}
            }
        },
        "anthropic": {
            "id": "anthropic",
            "name": "Anthropic",
            "api": "https://api.anthropic.com/v1",
            "env": ["ANTHROPIC_API_KEY"],
            "npm": "@ai-sdk/anthropic",
            "models": {
                "claude": {"id": "claude-x", "name": "Claude X"}
            }
        },
        "openrouter": {
            "name": "OpenRouter",
            "api": "https://openrouter.ai/api/v1/",
            "env": ["OPENROUTER_API_KEY"],
            "npm": "@openrouter/ai-sdk-provider",
            "models": {
                "m": {"id": "vendor/model", "name": "Model M"}
            }
        },
        "azure": {
            "id": "azure",
            "name": "Azure OpenAI",
            "api": "https://{resource}.openai.azure.com/openai/v1",
            "env": ["AZURE_API_KEY"],
            "npm": "@ai-sdk/azure",
            "models": {}
        },
        "azure-compat": {
            "id": "azure-compat",
            "name": "Azure Compatible",
            "api": "https://example.azure.com/v1",
            "env": [],
            "npm": "@ai-sdk/azure"
        },
        "local": {
            "id": "local",
            "name": "Local Server",
            "api": "http://localhost:11434/v1",
            "env": [],
            "npm": "@ai-sdk/openai-compatible",
            "models": {
                "key-only": {"status": "stable"}
            }
        },
        "not-http": {
            "id": "not-http",
            "name": "Not HTTP",
            "api": "ftp://example.com/v1",
            "npm": "@ai-sdk/openai"
        }
    }"#;

    #[test]
    fn parses_filters_and_sorts_providers_and_models() {
        let catalog = Catalog::parse(SAMPLE).unwrap();
        let ids: Vec<&str> = catalog.providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "anthropic",
                "azure-compat",
                "azure",
                "local",
                "not-http",
                "openai",
                "openrouter"
            ]
        );
        let openai = catalog.provider("openai").unwrap();
        assert_eq!(openai.name, "OpenAI");
        assert_eq!(openai.api.as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(openai.env, ["OPENAI_API_KEY"]);
        assert!(openai.compatible);
        let models: Vec<&str> = openai.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(models, ["Alpha", "Zeta"]);
        assert_eq!(openai.models[0].id, "gpt-alpha");
        // The provider key fills a missing id or name.
        let openrouter = catalog.provider("openrouter").unwrap();
        assert_eq!(openrouter.name, "OpenRouter");
        let local = catalog.provider("local").unwrap();
        assert!(local.compatible);
        assert_eq!(local.models.len(), 1);
        assert_eq!(local.models[0].id, "key-only");
        assert_eq!(local.models[0].name, "key-only");
    }

    #[test]
    fn compatibility_needs_a_callable_http_url_and_openai_style_npm() {
        let catalog = Catalog::parse(SAMPLE).unwrap();
        assert!(catalog.provider("openai").unwrap().compatible);
        assert!(catalog.provider("openrouter").unwrap().compatible);
        assert!(catalog.provider("local").unwrap().compatible);
        // Anthropic's SDK isn't OpenAI-compatible, and a templated URL can't be called as is.
        assert!(!catalog.provider("anthropic").unwrap().compatible);
        assert!(!catalog.provider("azure").unwrap().compatible);
        assert!(catalog.provider("azure-compat").unwrap().compatible);
        assert!(!catalog.provider("not-http").unwrap().compatible);
    }

    #[test]
    fn presets_are_compatible_providers_minus_nit_sources() {
        let catalog = Catalog::parse(SAMPLE).unwrap();
        let presets: Vec<&str> = catalog.presets().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(presets, ["azure-compat", "local", "openrouter"]);
    }

    #[test]
    fn base_url_lookup_normalizes_case_whitespace_and_trailing_slashes() {
        let catalog = Catalog::parse(SAMPLE).unwrap();
        assert_eq!(
            catalog
                .provider_by_base("  HTTPS://OPENROUTER.AI/API/V1///  ")
                .map(|p| p.id.as_str()),
            Some("openrouter")
        );
        assert_eq!(
            catalog
                .provider_by_base("http://localhost:11434/v1/")
                .map(|p| p.id.as_str()),
            Some("local")
        );
        assert_eq!(
            catalog.provider_by_base("https://api.openai.com/v1/chat"),
            None
        );
        assert_eq!(catalog.provider_by_base("   "), None);
        // A templated URL never matches a real address.
        assert_eq!(
            catalog.provider_by_base("https://{resource}.openai.azure.com/openai/v1"),
            None
        );
    }

    #[test]
    fn provider_lookup_is_by_id() {
        let catalog = Catalog::parse(SAMPLE).unwrap();
        assert_eq!(
            catalog.provider("openai").map(|p| p.name.as_str()),
            Some("OpenAI")
        );
        assert!(catalog.provider("missing").is_none());
        assert_eq!(
            catalog.provider("openai").unwrap().models[0].id,
            "gpt-alpha"
        );
    }

    #[test]
    fn a_catalog_that_is_not_an_object_is_an_error() {
        assert!(Catalog::parse("[]").is_err());
        assert!(Catalog::parse("not json").is_err());
    }
}
