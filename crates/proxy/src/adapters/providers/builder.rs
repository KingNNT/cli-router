//! Compose `Provider` adapters from a `Config` snapshot. Lives here so both
//! the daemon's composition root (`main.rs`) and the hot-reload path
//! (`LiveProvider::reload`) call the same code.

use super::account_usage::{
    AnthropicAccountUsage, CodexAccountUsage, DeepSeekAccountUsage, KimiAccountUsage,
    MinimaxAccountUsage, OpencodeGoAccountUsage, ZaiAccountUsage,
};
use super::minimax_stream;
use super::model_formats::ModelFormatTable;
use super::routing::{TargetSettings, TargetSpec};
use super::upstream::{UpstreamProvider, quirks_for};
use super::{AuthHeader, CodexProvider, RoutingProvider};
use crate::application::ports::{AccountUsagePort, AccountUsageRegistry, Provider, QuotaPort};
use crate::config::{
    AffinityConfig, AuthConfig, Config, CredentialConfig, ModelEntry, ModelTarget, ProviderConfig,
    ProviderKind, ProviderMode, RouterSettings, is_wildcard_model_name,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("provider '{0}' referenced by routing rule but not in providers list")]
    UnknownProvider(String),
    #[error("invalid glob pattern '{0}': {1}")]
    BadPattern(String, String),
    #[error("{0}")]
    AuthResolve(String),
    #[error("invalid model_formats: {0}")]
    InvalidModelFormats(String),
    #[error("model '{model}' names credential '{credential}', which is not in the credential list")]
    UnknownCredential { model: String, credential: String },
    #[error("model '{model}' names disabled credential '{credential}'")]
    DisabledCredential { model: String, credential: String },
}

/// Resolve a stored auth config into the header form the leaf sends.
/// `name` only labels the error when Codex auto-auth cannot read its file.
fn auth_header(name: &str, auth: &AuthConfig) -> Result<AuthHeader, BuildError> {
    Ok(match auth {
        AuthConfig::Passthrough => AuthHeader::Passthrough,
        AuthConfig::ApiKey { value } => AuthHeader::ApiKey(value.clone()),
        AuthConfig::Bearer { value } => AuthHeader::Bearer(value.clone()),
        AuthConfig::AnthropicOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthHeader::OAuth {
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            expires_at_ms: *expires_at_ms,
        },
        AuthConfig::OpenAiOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthHeader::OAuth {
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            expires_at_ms: *expires_at_ms,
        },
        AuthConfig::CodexAuto => {
            let tokens = crate::adapters::oauth::openai::read_auth_json()
                .map_err(|e| BuildError::AuthResolve(format!(
                    "provider '{}': CodexAuto requires ~/.codex/auth.json. Run 'codex login' first. ({e})",
                    name
                )))?;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let expires_at_ms = now_ms + tokens.expires_in.unwrap_or(3600) * 1000;
            AuthHeader::OAuth {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token.unwrap_or_default(),
                expires_at_ms,
            }
        }
    })
}

/// The fields a leaf is assembled from. Shared by the legacy `ProviderConfig`
/// path (which carries thinking and `model_formats` on the leaf) and the
/// `CredentialConfig` path (which carries neither: the router applies them per
/// model target).
struct LeafParts<'a> {
    name: &'a str,
    kind: ProviderKind,
    auth: AuthHeader,
    anthropic_base_url: &'a Option<String>,
    openai_base_url: &'a Option<String>,
    format_mode: crate::config::FormatMode,
    thinking_mode: crate::config::ThinkingMode,
    sanitize_empty_tools: bool,
    thinking_anthropic: Option<super::thinking::ThinkingInjection>,
    thinking_openai: Option<super::thinking::ThinkingInjection>,
    model_formats: ModelFormatTable,
}

fn assemble_leaf(
    parts: LeafParts<'_>,
    http: reqwest::Client,
) -> Result<Arc<dyn Provider>, BuildError> {
    let LeafParts {
        name,
        kind,
        auth,
        anthropic_base_url,
        openai_base_url,
        format_mode,
        thinking_mode,
        sanitize_empty_tools,
        thinking_anthropic,
        thinking_openai,
        model_formats,
    } = parts;

    // Codex is bespoke: translates to the OpenAI Responses API.
    if let ProviderKind::Codex = kind {
        return Ok(Arc::new(CodexProvider::configure_with_thinking(
            http,
            openai_base_url.clone(),
            auth,
            thinking_openai,
        )));
    }

    // Validate at least one endpoint is configured.
    let has_anthropic = anthropic_base_url.as_deref().is_some_and(|s| !s.is_empty());
    let has_openai = openai_base_url.as_deref().is_some_and(|s| !s.is_empty());
    if !has_anthropic && !has_openai {
        return Err(BuildError::AuthResolve(format!(
            "provider '{name}': at least one of anthropic_base_url / openai_base_url is required"
        )));
    }

    let thinking = match thinking_mode {
        crate::config::ThinkingMode::SplitOnly => minimax_stream::ThinkingMode::SplitOnly,
        crate::config::ThinkingMode::StripAll => minimax_stream::ThinkingMode::StripAll,
    };
    let quirks = quirks_for(kind, thinking, sanitize_empty_tools);
    Ok(Arc::new(
        UpstreamProvider::new(
            name.to_string(),
            anthropic_base_url.clone(),
            openai_base_url.clone(),
            auth,
            quirks,
            http,
        )
        .with_format_mode(format_mode)
        .with_model_formats(model_formats)
        .with_thinking(thinking_anthropic, thinking_openai),
    ))
}

/// Build a single leaf provider from one `ProviderConfig` row.
pub fn build_leaf(
    p: &ProviderConfig,
    http: reqwest::Client,
) -> Result<Arc<dyn Provider>, BuildError> {
    let auth = auth_header(&p.name, &p.auth)?;
    let (thinking_anthropic, thinking_openai) =
        match super::thinking::thinking_patch(p.kind, p.thinking_level) {
            Some(patch) => (
                patch
                    .anthropic
                    .map(|v| super::thinking::ThinkingInjection::new(v, p.thinking_force)),
                patch
                    .openai
                    .map(|v| super::thinking::ThinkingInjection::new(v, p.thinking_force)),
            ),
            None => (None, None),
        };
    // Compiled once at build time, not per request.
    let model_formats = match p.model_formats.as_deref() {
        Some(rules) if !rules.trim().is_empty() => {
            ModelFormatTable::parse(rules).map_err(BuildError::InvalidModelFormats)?
        }
        _ => ModelFormatTable::empty(),
    };
    assemble_leaf(
        LeafParts {
            name: &p.name,
            kind: p.kind,
            auth,
            anthropic_base_url: &p.anthropic_base_url,
            openai_base_url: &p.openai_base_url,
            format_mode: p.format_mode,
            thinking_mode: p.thinking_mode,
            sanitize_empty_tools: p.sanitize_empty_tools,
            thinking_anthropic,
            thinking_openai,
            model_formats,
        },
        http,
    )
}

/// Build the leaf for one credential. Thinking and wire format are not part
/// of the leaf: the router applies them per model target.
pub fn build_credential_leaf(
    c: &CredentialConfig,
    http: reqwest::Client,
) -> Result<Arc<dyn Provider>, BuildError> {
    assemble_leaf(
        LeafParts {
            name: &c.name,
            kind: c.kind,
            auth: auth_header(&c.name, &c.auth)?,
            anthropic_base_url: &c.anthropic_base_url,
            openai_base_url: &c.openai_base_url,
            format_mode: c.format_mode,
            thinking_mode: c.thinking_mode,
            sanitize_empty_tools: c.sanitize_empty_tools,
            thinking_anthropic: None,
            thinking_openai: None,
            model_formats: ModelFormatTable::empty(),
        },
        http,
    )
}

/// Build the per-name leaf map.
pub fn build_leaves(
    providers: &[ProviderConfig],
    http: reqwest::Client,
) -> Result<HashMap<String, Arc<dyn Provider>>, BuildError> {
    providers
        .iter()
        .filter(|p| p.mode.is_routable())
        .map(|p| Ok((p.name.clone(), build_leaf(p, http.clone())?)))
        .collect()
}

/// Build the top-level `RoutingProvider` from the config + a pre-built leaf
/// map. Returns the routing provider as `Arc<dyn Provider>`.
pub fn build_routing_provider(
    cfg: &Config,
    leaves: &HashMap<String, Arc<dyn Provider>>,
    quota: Arc<dyn QuotaPort>,
) -> Result<Arc<dyn Provider>, BuildError> {
    // Collect rules with their original index as default priority.
    let mut indexed: Vec<(u32, &crate::config::RoutingRule)> = cfg
        .routing
        .iter()
        .enumerate()
        .map(|(i, r)| (r.priority.unwrap_or(i as u32), r))
        .collect();
    // Sort by priority (lower = higher priority = checked first).
    indexed.sort_by_key(|(pri, _)| *pri);

    // Per-provider concurrency overrides, keyed by provider name. Set before
    // any rule() so each pool entry picks up its configured limit.
    let concurrency: HashMap<String, usize> = cfg
        .providers
        .iter()
        .filter_map(|p| p.max_concurrent.map(|n| (p.name.clone(), n)))
        .collect();

    // Providers parked in monitor mode still exist in config — their account
    // usage keeps being polled — but they must not appear in any rule. Drop
    // them from the chains rather than rejecting the rule, so parking a
    // provider never requires editing routing.
    let parked: std::collections::HashSet<&str> = cfg
        .providers
        .iter()
        .filter(|p| p.mode == crate::config::ProviderMode::Monitor)
        .map(|p| p.name.as_str())
        .collect();

    let mut builder = RoutingProvider::builder().concurrency(concurrency);
    for (_pri, rule) in indexed {
        let pattern = rule.match_spec.model.as_deref().unwrap_or("*");
        let mut chain = std::iter::once(&rule.provider)
            .chain(rule.fallback.iter())
            .filter(|n| !parked.contains(n.as_str()));
        // An all-parked rule is skipped entirely; the next rule by priority
        // gets the model, and if none matches the client sees "no provider".
        let Some(primary_name) = chain.next() else {
            tracing::warn!(
                pattern,
                provider = %rule.provider,
                "routing rule skipped: every provider in it is in monitor mode"
            );
            continue;
        };
        if primary_name != &rule.provider {
            tracing::warn!(
                pattern,
                parked = %rule.provider,
                promoted = %primary_name,
                "routing rule primary is in monitor mode; using its fallback"
            );
        }
        let named: Vec<(String, Arc<dyn Provider>)> = std::iter::once(primary_name)
            .chain(chain)
            .map(|n| {
                leaves
                    .get(n)
                    .cloned()
                    .map(|p| (n.clone(), p))
                    .ok_or_else(|| BuildError::UnknownProvider(n.clone()))
            })
            .collect::<Result<_, _>>()?;
        builder = builder
            .rule_named(pattern, rule.strategy, named)
            .map_err(|e| BuildError::BadPattern(pattern.into(), e.to_string()))?;
    }
    for alias in &cfg.models {
        let mut targets = Vec::with_capacity(alias.targets.len());
        for t in &alias.targets {
            if parked.contains(t.provider.as_str()) {
                continue;
            }
            let leaf = leaves
                .get(&t.provider)
                .cloned()
                .ok_or_else(|| BuildError::UnknownProvider(t.provider.clone()))?;
            targets.push((t.provider.clone(), leaf, t.model.clone()));
        }
        if targets.is_empty() {
            // Requests for the alias fall through to namespaces and rules.
            tracing::warn!(
                model = %alias.name,
                "model alias skipped: every target is in monitor mode"
            );
            continue;
        }
        builder = builder.alias(&alias.name, alias.strategy, targets);
    }
    Ok(Arc::new(
        builder
            .leaves(leaves.clone())
            .affinity(cfg.affinity.clone())
            .quota(quota)
            .router(cfg.router)
            .build(),
    ))
}

/// Build leaves + routing in one shot, wiring in the given quota handle.
/// The caller is responsible for supplying the live quota so that enforcement
/// survives hot-reload. Pass `Arc::new(NoopQuota)` in tests or static builds
/// that do not need enforcement.
pub fn build_from_config(
    cfg: &Config,
    http: reqwest::Client,
    quota: Arc<dyn QuotaPort>,
) -> Result<Arc<dyn Provider>, BuildError> {
    let leaves = build_leaves(&cfg.providers, http)?;
    build_routing_provider(cfg, &leaves, quota)
}

/// The per-target settings a model target asks for on a credential of `kind`:
/// the thinking patch (one branch per wire format) and the forced format.
fn target_settings(kind: ProviderKind, target: &ModelTarget) -> TargetSettings {
    let (thinking_anthropic, thinking_openai) =
        match super::thinking::thinking_patch(kind, target.thinking_level) {
            Some(patch) => (
                patch
                    .anthropic
                    .map(|v| super::thinking::ThinkingInjection::new(v, target.thinking_force)),
                patch
                    .openai
                    .map(|v| super::thinking::ThinkingInjection::new(v, target.thinking_force)),
            ),
            None => (None, None),
        };
    TargetSettings {
        thinking_anthropic,
        thinking_openai,
        format: target.format,
    }
}

/// Build the router for a credential list and a model list.
///
/// Resolution is exact model name, then `credential/model` namespace, then
/// wildcard model names in list order. A credential in `monitor` mode is
/// never routed to: it is dropped from every model's targets, and a model
/// left with no target is skipped so the request falls through to the next
/// match. A target naming a missing or `disabled` credential fails the build.
///
/// Pass the live quota handle so enforcement survives hot reload; tests that
/// do not need enforcement pass `Arc::new(NoopQuota)`.
pub fn build_from_model_list(
    credentials: &[CredentialConfig],
    models: &[ModelEntry],
    affinity: &AffinityConfig,
    router: RouterSettings,
    http: reqwest::Client,
    quota: Arc<dyn QuotaPort>,
) -> Result<Arc<dyn Provider>, BuildError> {
    let leaves: HashMap<String, Arc<dyn Provider>> = credentials
        .iter()
        .filter(|c| c.mode.is_routable())
        .map(|c| Ok((c.name.clone(), build_credential_leaf(c, http.clone())?)))
        .collect::<Result<_, BuildError>>()?;
    let concurrency: HashMap<String, usize> = credentials
        .iter()
        .filter_map(|c| c.max_concurrent.map(|n| (c.name.clone(), n)))
        .collect();

    let mut builder = RoutingProvider::builder().concurrency(concurrency);
    for model in models {
        let wildcard = is_wildcard_model_name(&model.name);
        let mut targets = Vec::with_capacity(model.targets.len());
        for t in &model.targets {
            let credential = credentials
                .iter()
                .find(|c| c.name == t.credential)
                .ok_or_else(|| BuildError::UnknownCredential {
                    model: model.name.clone(),
                    credential: t.credential.clone(),
                })?;
            match credential.mode {
                ProviderMode::Enabled => {}
                ProviderMode::Monitor => continue,
                ProviderMode::Disabled => {
                    return Err(BuildError::DisabledCredential {
                        model: model.name.clone(),
                        credential: t.credential.clone(),
                    });
                }
            }
            let settings = target_settings(credential.kind, t);
            // A `credential/model` request inherits how the first model entry
            // naming that credential serves a model of this name.
            let glob = if wildcard {
                model.name.clone()
            } else {
                globset::escape(&model.name)
            };
            builder = builder
                .inherit_for_namespace(&t.credential, &glob, settings.clone())
                .map_err(|e| BuildError::BadPattern(model.name.clone(), e.to_string()))?;
            targets.push(TargetSpec {
                id: t.credential.clone(),
                leaf: leaves[&t.credential].clone(),
                // `"*"` passes the client's model name through.
                model: (t.model != "*").then(|| t.model.clone()),
                settings,
            });
        }
        if targets.is_empty() {
            tracing::warn!(
                model = %model.name,
                "model skipped: every target is in monitor mode"
            );
            continue;
        }
        builder = if wildcard {
            builder
                .wildcard_model(&model.name, model.strategy, targets)
                .map_err(|e| BuildError::BadPattern(model.name.clone(), e.to_string()))?
        } else {
            builder.exact_model(&model.name, model.strategy, targets)
        };
    }
    Ok(Arc::new(
        builder
            .leaves(leaves)
            .affinity(affinity.clone())
            .quota(quota)
            .router(router)
            .build(),
    ))
}

/// Build the per-name account usage adapter map.
///
/// Z.ai providers get a `ZaiAccountUsage` adapter (hits Z.ai's monitoring API).
/// Anthropic providers get an `AnthropicAccountUsage` adapter that hits the
/// undocumented `/api/oauth/usage` endpoint when configured with OAuth auth,
/// and returns `None` for API-key auth.
///
/// `config` is shared so the Anthropic adapter can read the **current**
/// OAuth access token on each call — the background `token_refresh` task
/// updates it in place every 60s.
pub fn build_account_usage(
    config: Arc<std::sync::RwLock<Config>>,
) -> HashMap<String, Arc<dyn AccountUsagePort>> {
    let providers: Vec<ProviderConfig> = {
        let cfg = config.read().expect("config rwlock poisoned");
        cfg.providers.clone()
    };
    providers
        .iter()
        .filter(|p| p.mode.is_monitored())
        .map(|p| {
            let adapter: Arc<dyn AccountUsagePort> = match p.kind {
                ProviderKind::Zai => {
                    let base_url = derive_monitor_base_url(p);
                    let token = resolve_auth_token(&p.auth);
                    Arc::new(ZaiAccountUsage::new(p.name.clone(), token, base_url))
                }
                ProviderKind::Anthropic => {
                    Arc::new(AnthropicAccountUsage::new(p.name.clone(), config.clone()))
                }
                ProviderKind::DeepSeek => {
                    let token = resolve_auth_token(&p.auth);
                    Arc::new(DeepSeekAccountUsage::new(p.name.clone(), token))
                }
                ProviderKind::OpenAi | ProviderKind::Muse => {
                    Arc::new(super::account_usage::noop::NoopAccountUsage)
                }
                ProviderKind::Codex => Arc::new(CodexAccountUsage::new(
                    p.name.clone(),
                    p.openai_base_url.clone(),
                    p.auth.clone(),
                )),
                ProviderKind::Minimax => {
                    let token = resolve_auth_token(&p.auth);
                    Arc::new(MinimaxAccountUsage::new(
                        p.name.clone(),
                        token,
                        p.anthropic_base_url.clone(),
                    ))
                }
                ProviderKind::Kimi => {
                    let token = resolve_auth_token(&p.auth);
                    Arc::new(KimiAccountUsage::new(
                        p.name.clone(),
                        token,
                        p.anthropic_base_url.clone(),
                        p.openai_base_url.clone(),
                    ))
                }
                ProviderKind::OpencodeGo => {
                    let token = resolve_auth_token(&p.auth);
                    Arc::new(OpencodeGoAccountUsage::new(
                        p.name.clone(),
                        token,
                        p.anthropic_base_url.clone(),
                        p.openai_base_url.clone(),
                    ))
                }
            };
            (p.name.clone(), adapter)
        })
        .collect()
}

/// Hot-reloading account-usage registry.
///
/// Rebuilds the adapter map only when the configured provider *set* changes
/// (tracked by sorted provider name), so a provider added at runtime appears
/// in the account tab without a daemon restart. While the set is stable the
/// cached adapter instances are reused — this preserves each adapter's
/// internal response cache (notably Anthropic's 5-minute / 429-protection
/// cache, which a rebuild-every-call approach would throw away). The OAuth
/// access token is *not* part of the key: the Anthropic adapter reads it live
/// from the shared config, and the background refresh rotates it every 60s.
pub struct LiveAccountUsage {
    config: Arc<RwLock<Config>>,
    cache: Mutex<CachedAdapters>,
}

struct CachedAdapters {
    names: Vec<String>,
    map: HashMap<String, Arc<dyn AccountUsagePort>>,
}

impl LiveAccountUsage {
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self {
            config,
            cache: Mutex::new(CachedAdapters {
                names: Vec::new(),
                map: HashMap::new(),
            }),
        }
    }
}

impl AccountUsageRegistry for LiveAccountUsage {
    fn adapters(&self) -> HashMap<String, Arc<dyn AccountUsagePort>> {
        // Key on the *monitored* provider set so changing a provider's `mode`
        // rebuilds the map (disabled providers are excluded from the account
        // tab).
        let names = {
            let cfg = self.config.read().expect("config rwlock poisoned");
            let mut n: Vec<String> = cfg
                .providers
                .iter()
                .filter(|p| p.mode.is_monitored())
                .map(|p| p.name.clone())
                .collect();
            n.sort();
            n
        };
        let mut cache = self.cache.lock().expect("account usage cache poisoned");
        if cache.names != names {
            cache.map = build_account_usage(self.config.clone());
            cache.names = names;
        }
        cache.map.clone()
    }
}

/// Extract the bearer token value from an auth config for use in
/// the Z.ai monitoring API (`Authorization: <token>` header).
fn resolve_auth_token(auth: &AuthConfig) -> String {
    match auth {
        AuthConfig::ApiKey { value } => value.clone(),
        AuthConfig::Bearer { value } => value.clone(),
        AuthConfig::AnthropicOAuth { access_token, .. } => access_token.clone(),
        AuthConfig::OpenAiOAuth { access_token, .. } => access_token.clone(),
        AuthConfig::CodexAuto => String::new(),
        AuthConfig::Passthrough => String::new(),
    }
}

/// Derive the monitoring base URL from a provider config.
/// The Z.ai monitoring API lives at scheme+host (e.g. "https://api.z.ai"),
/// not at the full openai_base_url path.
fn derive_monitor_base_url(p: &ProviderConfig) -> String {
    // Try to extract scheme+host from openai_base_url first, then anthropic_base_url.
    p.openai_base_url
        .as_deref()
        .or(p.anthropic_base_url.as_deref())
        .and_then(|u| {
            let idx = u.find("://")?;
            let rest = &u[idx + 3..];
            let end = rest.find('/').unwrap_or(rest.len());
            Some(format!("{}{}", &u[..idx + 3], &rest[..end]))
        })
        .unwrap_or_else(|| "https://api.z.ai".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AuthConfig, ProviderKind, ProviderMode, ThinkingMode};

    fn cfg(openai: Option<&str>, base: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            name: "zai".into(),
            kind: ProviderKind::Zai,
            auth: AuthConfig::Bearer { value: "x".into() },
            anthropic_base_url: base.map(str::to_string),
            openai_base_url: openai.map(str::to_string),
            thinking_mode: ThinkingMode::SplitOnly,
            format_mode: crate::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        }
    }

    #[test]
    fn minimax_config_builds_dual_capable_provider() {
        let p = build_leaf(
            &ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "mm".into(),
                kind: ProviderKind::Minimax,
                mode: ProviderMode::Enabled,
                auth: AuthConfig::Bearer { value: "k".into() },
                anthropic_base_url: Some("https://api.minimax.io/anthropic".into()),
                openai_base_url: Some("https://api.minimax.io/v1".into()),
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                model_formats: None,
            },
            reqwest::Client::new(),
        )
        .unwrap();
        let sup = p.supported_formats();
        assert!(sup.anthropic && sup.openai);
    }

    #[test]
    fn build_leaf_resolves_the_thinking_level_into_the_request() {
        let cfg = ProviderConfig {
            name: "deepseek".into(),
            kind: ProviderKind::DeepSeek,
            auth: AuthConfig::Bearer { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: Some("https://api.deepseek.com/v1".into()),
            format_mode: crate::config::FormatMode::Both,
            thinking_level: crate::config::ThinkingLevel::Max,
            thinking_force: true,
            thinking_mode: ThinkingMode::SplitOnly,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        };
        // Building must succeed and the provider must advertise the OpenAI
        // endpoint; the patch itself is covered by the UpstreamProvider tests.
        let provider = build_leaf(&cfg, reqwest::Client::new()).unwrap();
        assert!(provider.supported_formats().openai);
    }

    fn credential(name: &str, mode: ProviderMode) -> CredentialConfig {
        CredentialConfig {
            name: name.into(),
            mode,
            kind: ProviderKind::DeepSeek,
            auth: AuthConfig::Bearer { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: Some("https://api.deepseek.com/v1".into()),
            format_mode: crate::config::FormatMode::Both,
            thinking_mode: ThinkingMode::SplitOnly,
            max_concurrent: None,
            sanitize_empty_tools: false,
        }
    }

    fn model(name: &str, credential: &str) -> ModelEntry {
        ModelEntry {
            name: name.into(),
            strategy: crate::config::RoutingStrategy::Failover,
            targets: vec![ModelTarget {
                credential: credential.into(),
                model: "*".into(),
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                format: None,
            }],
        }
    }

    fn build_list(
        credentials: &[CredentialConfig],
        models: &[ModelEntry],
    ) -> Result<Arc<dyn Provider>, BuildError> {
        build_from_model_list(
            credentials,
            models,
            &AffinityConfig::default(),
            RouterSettings::default(),
            reqwest::Client::new(),
            Arc::new(crate::adapters::quota::NoopQuota),
        )
    }

    #[test]
    fn credential_leaf_with_no_urls_is_rejected() {
        let mut c = credential("bad", ProviderMode::Enabled);
        c.openai_base_url = None;
        assert!(build_credential_leaf(&c, reqwest::Client::new()).is_err());
    }

    #[test]
    fn model_list_build_skips_monitor_credentials_but_rejects_unknown_and_disabled() {
        let creds = [
            credential("on", ProviderMode::Enabled),
            credential("parked", ProviderMode::Monitor),
            credential("off", ProviderMode::Disabled),
        ];
        assert!(build_list(&creds, &[model("a", "on"), model("b", "parked")]).is_ok());
        assert!(matches!(
            build_list(&creds, &[model("a", "typo")]),
            Err(BuildError::UnknownCredential { .. })
        ));
        assert!(matches!(
            build_list(&creds, &[model("a", "off")]),
            Err(BuildError::DisabledCredential { .. })
        ));
    }

    #[test]
    fn model_list_build_rejects_a_bad_glob() {
        let creds = [credential("on", ProviderMode::Enabled)];
        assert!(matches!(
            build_list(&creds, &[model("a[", "on")]),
            Err(BuildError::BadPattern(..))
        ));
    }

    #[test]
    fn provider_with_no_urls_is_rejected() {
        let err = build_leaf(
            &ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "bad".into(),
                kind: ProviderKind::DeepSeek,
                mode: ProviderMode::Enabled,
                auth: AuthConfig::Bearer { value: "k".into() },
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                model_formats: None,
            },
            reqwest::Client::new(),
        );
        assert!(err.is_err());
    }

    #[test]
    fn build_leaves_excludes_disabled_provider() {
        let cfg = Config {
            providers: vec![
                ProviderConfig {
                    thinking_level: crate::config::ThinkingLevel::Unset,
                    thinking_force: false,
                    name: "on".into(),
                    kind: ProviderKind::Anthropic,
                    mode: ProviderMode::Enabled,
                    auth: AuthConfig::Passthrough,
                    anthropic_base_url: Some("https://api.anthropic.com".into()),
                    openai_base_url: None,
                    thinking_mode: ThinkingMode::SplitOnly,
                    format_mode: crate::config::FormatMode::Both,
                    max_concurrent: None,
                    sanitize_empty_tools: false,
                    model_formats: None,
                },
                ProviderConfig {
                    thinking_level: crate::config::ThinkingLevel::Unset,
                    thinking_force: false,
                    name: "off".into(),
                    kind: ProviderKind::Anthropic,
                    mode: ProviderMode::Disabled,
                    auth: AuthConfig::Passthrough,
                    anthropic_base_url: None,
                    openai_base_url: None,
                    thinking_mode: ThinkingMode::SplitOnly,
                    format_mode: crate::config::FormatMode::Both,
                    max_concurrent: None,
                    sanitize_empty_tools: false,
                    model_formats: None,
                },
            ],
            port: 0,
            proxy_db: std::path::PathBuf::new(),
            pricing_db: std::path::PathBuf::new(),
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        };
        let leaves = build_leaves(&cfg.providers, reqwest::Client::new()).unwrap();
        assert!(leaves.contains_key("on"));
        assert!(!leaves.contains_key("off"));
    }

    #[test]
    fn derive_monitor_base_url_strips_path_from_openai_url() {
        let url = derive_monitor_base_url(&cfg(Some("https://api.z.ai/api/coding/paas/v4"), None));
        assert_eq!(url, "https://api.z.ai");
    }

    #[test]
    fn derive_monitor_base_url_falls_back_to_base_url() {
        let url = derive_monitor_base_url(&cfg(None, Some("http://localhost:1234/v1")));
        assert_eq!(url, "http://localhost:1234");
    }

    #[test]
    fn derive_monitor_base_url_handles_url_with_no_path() {
        let url = derive_monitor_base_url(&cfg(Some("https://api.z.ai"), None));
        assert_eq!(url, "https://api.z.ai");
    }

    #[test]
    fn derive_monitor_base_url_defaults_when_unset() {
        let url = derive_monitor_base_url(&cfg(None, None));
        assert_eq!(url, "https://api.z.ai");
    }

    #[test]
    fn build_account_usage_excludes_disabled_provider() {
        let config = Config {
            providers: vec![
                ProviderConfig {
                    thinking_level: crate::config::ThinkingLevel::Unset,
                    thinking_force: false,
                    name: "on".into(),
                    kind: ProviderKind::Codex,
                    mode: ProviderMode::Enabled,
                    auth: AuthConfig::Bearer {
                        value: "token".into(),
                    },
                    anthropic_base_url: None,
                    openai_base_url: Some("https://example.test/backend-api/codex".into()),
                    thinking_mode: ThinkingMode::SplitOnly,
                    format_mode: crate::config::FormatMode::Both,
                    max_concurrent: None,
                    sanitize_empty_tools: false,
                    model_formats: None,
                },
                ProviderConfig {
                    thinking_level: crate::config::ThinkingLevel::Unset,
                    thinking_force: false,
                    name: "off".into(),
                    kind: ProviderKind::Codex,
                    mode: ProviderMode::Disabled,
                    auth: AuthConfig::Bearer {
                        value: "token".into(),
                    },
                    anthropic_base_url: None,
                    openai_base_url: Some("https://example.test/backend-api/codex".into()),
                    thinking_mode: ThinkingMode::SplitOnly,
                    format_mode: crate::config::FormatMode::Both,
                    max_concurrent: None,
                    sanitize_empty_tools: false,
                    model_formats: None,
                },
            ],
            ..empty_config()
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        assert!(adapters.contains_key("on"));
        assert!(
            !adapters.contains_key("off"),
            "disabled providers must not appear in the account-usage map"
        );
    }

    #[test]
    fn live_account_usage_drops_provider_when_disabled() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        config.write().unwrap().providers.push(ProviderConfig {
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            name: "claude".to_string(),
            kind: ProviderKind::Anthropic,
            auth: AuthConfig::AnthropicOAuth {
                access_token: "sk-ant-oat01-x".to_string(),
                refresh_token: "r".to_string(),
                expires_at_ms: 0,
            },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: ThinkingMode::SplitOnly,
            format_mode: crate::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        });
        let live = LiveAccountUsage::new(config.clone());

        assert!(
            live.adapters().contains_key("claude"),
            "enabled provider should appear"
        );

        // Toggle it off at runtime, as the admin API does.
        config.write().unwrap().providers[0].mode = ProviderMode::Disabled;

        assert!(
            !live.adapters().contains_key("claude"),
            "disabling a provider must remove it from the account-usage map"
        );
    }

    #[test]
    fn live_account_usage_keeps_a_provider_parked_in_monitor_mode() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        config.write().unwrap().providers.push(ProviderConfig {
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            name: "claude".to_string(),
            kind: ProviderKind::Anthropic,
            auth: AuthConfig::AnthropicOAuth {
                access_token: "sk-ant-oat01-x".to_string(),
                refresh_token: "r".to_string(),
                expires_at_ms: 0,
            },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: ThinkingMode::SplitOnly,
            format_mode: crate::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        });
        let live = LiveAccountUsage::new(config.clone());
        assert!(live.adapters().contains_key("claude"));

        config.write().unwrap().providers[0].mode = ProviderMode::Monitor;

        assert!(
            live.adapters().contains_key("claude"),
            "monitor mode exists to keep watching the account, so the adapter must stay"
        );
    }

    #[test]
    fn build_leaves_excludes_monitor_provider() {
        let providers = vec![
            ProviderConfig {
                mode: ProviderMode::Monitor,
                ..cfg(None, Some("https://api.anthropic.com"))
            },
            ProviderConfig {
                name: "live".into(),
                ..cfg(None, Some("https://api.anthropic.com"))
            },
        ];
        let leaves = build_leaves(&providers, reqwest::Client::new()).unwrap();
        assert!(leaves.contains_key("live"));
        assert!(
            !leaves.contains_key("zai"),
            "a monitor-mode provider must not be routable"
        );
    }

    #[test]
    fn build_account_usage_maps_codex_to_supported_adapter() {
        let config = Config {
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "codex-main".to_string(),
                kind: ProviderKind::Codex,
                anthropic_base_url: None,
                openai_base_url: Some("https://example.test/backend-api/codex".to_string()),
                auth: AuthConfig::Bearer {
                    value: "token-123".to_string(),
                },
                thinking_mode: ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            ..Config {
                port: 0,
                proxy_db: std::path::PathBuf::new(),
                pricing_db: std::path::PathBuf::new(),
                providers: vec![],
                routing: vec![],
                affinity: Default::default(),
                quota: vec![],
                models: vec![],
                router: Default::default(),
            }
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        let adapter = adapters.get("codex-main").expect("codex adapter exists");

        let result = adapter.fetch_usage();

        assert!(result.is_some(), "Codex should not use NoopAccountUsage");
    }

    #[test]
    fn build_account_usage_maps_opencode_go_to_supported_adapter() {
        let config = Config {
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "opencode_go".to_string(),
                kind: ProviderKind::OpencodeGo,
                anthropic_base_url: None,
                // Unroutable port: the call fails immediately, so the adapter
                // reports an error instead of reaching the real gateway.
                openai_base_url: Some("http://127.0.0.1:1/v1".to_string()),
                auth: AuthConfig::ApiKey {
                    value: "key-123".to_string(),
                },
                thinking_mode: ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            ..empty_config()
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        let adapter = adapters.get("opencode_go").expect("adapter exists");

        let result = adapter.fetch_usage();

        assert!(
            result.is_some(),
            "OpenCode Go should not use NoopAccountUsage"
        );
    }

    fn empty_config() -> Config {
        Config {
            port: 0,
            proxy_db: std::path::PathBuf::new(),
            pricing_db: std::path::PathBuf::new(),
            providers: vec![],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        }
    }

    #[test]
    fn live_account_usage_picks_up_provider_added_at_runtime() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        let live = LiveAccountUsage::new(config.clone());

        // No providers configured yet → empty map.
        assert!(live.adapters().is_empty(), "no providers means no adapters");

        // Add an Anthropic provider at runtime (as the admin API does).
        config.write().unwrap().providers.push(ProviderConfig {
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            name: "claude".to_string(),
            kind: ProviderKind::Anthropic,
            auth: AuthConfig::AnthropicOAuth {
                access_token: "sk-ant-oat01-x".to_string(),
                refresh_token: "r".to_string(),
                expires_at_ms: 0,
            },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: ThinkingMode::SplitOnly,
            format_mode: crate::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        });

        // The registry must surface the newly added provider without a restart.
        let adapters = live.adapters();
        assert!(
            adapters.contains_key("claude"),
            "provider added at runtime must appear in the account-usage map"
        );
    }

    #[test]
    fn live_account_usage_reuses_adapters_while_provider_set_is_stable() {
        let mut config = empty_config();
        config.providers.push(ProviderConfig {
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            name: "claude".to_string(),
            kind: ProviderKind::Anthropic,
            auth: AuthConfig::AnthropicOAuth {
                access_token: "sk-ant-oat01-x".to_string(),
                refresh_token: "r".to_string(),
                expires_at_ms: 0,
            },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: ThinkingMode::SplitOnly,
            format_mode: crate::config::FormatMode::Both,
            max_concurrent: None,
            sanitize_empty_tools: false,
            mode: ProviderMode::Enabled,
            model_formats: None,
        });
        let live = LiveAccountUsage::new(Arc::new(std::sync::RwLock::new(config)));

        let first = live.adapters();
        let second = live.adapters();

        // Same provider set → same adapter instance (preserves response cache).
        assert!(
            Arc::ptr_eq(first.get("claude").unwrap(), second.get("claude").unwrap()),
            "adapter instances must be reused when the provider set is unchanged"
        );
    }
}
