//! Compose `Provider` adapters from a `Config` snapshot. Lives here so both
//! the daemon's composition root (`main.rs`) and the hot-reload path
//! (`LiveProvider::reload`) call the same code.

use super::account_usage::{
    AnthropicAccountUsage, CodexAccountUsage, DeepSeekAccountUsage, KimiAccountUsage,
    MinimaxAccountUsage, OpencodeGoAccountUsage, ZaiAccountUsage,
};
use super::minimax_stream;
use super::routing::{TargetSettings, TargetSpec};
use super::upstream::{UpstreamProvider, quirks_for};
use super::{AuthHeader, CodexProvider, RoutingProvider};
use crate::application::ports::{AccountUsagePort, AccountUsageRegistry, Provider, QuotaPort};
use crate::config::{
    AffinityConfig, AuthConfig, Config, CredentialConfig, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, RouterSettings, is_wildcard_model_name,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("invalid glob pattern '{0}': {1}")]
    BadPattern(String, String),
    #[error("{0}")]
    AuthResolve(String),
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
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            // Tokens the proxy refreshed itself win over a stale file.
            if let Some(t) = super::codex_auto::fresh(name, now_ms) {
                return Ok(AuthHeader::OAuth {
                    access_token: t.access_token,
                    refresh_token: t.refresh_token,
                    expires_at_ms: t.expires_at_ms,
                });
            }
            let tokens = crate::adapters::oauth::openai::read_auth_json()
                .map_err(|e| BuildError::AuthResolve(format!(
                    "credential '{}': CodexAuto requires ~/.codex/auth.json. Run 'codex login' first. ({e})",
                    name
                )))?;
            let expires_at_ms = now_ms + tokens.expires_in.unwrap_or(3600) * 1000;
            AuthHeader::OAuth {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token.unwrap_or_default(),
                expires_at_ms,
            }
        }
    })
}

/// Build the leaf for one credential. Thinking and wire format are not part
/// of the leaf: the router applies them per model target.
pub fn build_credential_leaf(
    c: &CredentialConfig,
    http: reqwest::Client,
) -> Result<Arc<dyn Provider>, BuildError> {
    let auth = auth_header(&c.name, &c.auth)?;

    // Codex is bespoke: translates to the OpenAI Responses API.
    if let ProviderKind::Codex = c.kind {
        return Ok(Arc::new(CodexProvider::configure(
            http,
            c.openai_base_url.clone(),
            auth,
        )));
    }

    // Validate at least one endpoint is configured.
    let has_anthropic = c
        .anthropic_base_url
        .as_deref()
        .is_some_and(|s| !s.is_empty());
    let has_openai = c.openai_base_url.as_deref().is_some_and(|s| !s.is_empty());
    if !has_anthropic && !has_openai {
        return Err(BuildError::AuthResolve(format!(
            "credential '{}': at least one of anthropic_base_url / openai_base_url is required",
            c.name
        )));
    }

    let thinking = match c.thinking_mode {
        crate::config::ThinkingMode::SplitOnly => minimax_stream::ThinkingMode::SplitOnly,
        crate::config::ThinkingMode::StripAll => minimax_stream::ThinkingMode::StripAll,
    };
    let quirks = quirks_for(c.kind, thinking, c.sanitize_empty_tools);
    Ok(Arc::new(
        UpstreamProvider::new(
            c.name.clone(),
            c.anthropic_base_url.clone(),
            c.openai_base_url.clone(),
            auth,
            quirks,
            http,
        )
        .with_format_mode(c.format_mode),
    ))
}

/// Build the router for a whole config snapshot, wiring in the given quota
/// handle. The caller supplies the live quota so enforcement survives hot
/// reload; tests that do not need enforcement pass `Arc::new(NoopQuota)`.
pub fn build_from_config(
    cfg: &Config,
    http: reqwest::Client,
    quota: Arc<dyn QuotaPort>,
) -> Result<Arc<dyn Provider>, BuildError> {
    build_from_model_list(
        &cfg.credentials,
        &cfg.models,
        &cfg.affinity,
        cfg.router,
        http,
        quota,
    )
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
    let credentials: Vec<CredentialConfig> = {
        let cfg = config.read().expect("config rwlock poisoned");
        cfg.credentials.clone()
    };
    credentials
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
                .credentials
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

/// Derive the monitoring base URL from a credential.
/// The Z.ai monitoring API lives at scheme+host (e.g. "https://api.z.ai"),
/// not at the full openai_base_url path.
fn derive_monitor_base_url(p: &CredentialConfig) -> String {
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
    use crate::config::{AuthConfig, FormatMode, ProviderKind, ProviderMode, ThinkingMode};

    fn credential_of(
        name: &str,
        kind: ProviderKind,
        auth: AuthConfig,
        anthropic: Option<&str>,
        openai: Option<&str>,
    ) -> CredentialConfig {
        CredentialConfig {
            name: name.into(),
            mode: ProviderMode::Enabled,
            kind,
            auth,
            anthropic_base_url: anthropic.map(str::to_string),
            openai_base_url: openai.map(str::to_string),
            format_mode: FormatMode::Both,
            thinking_mode: ThinkingMode::SplitOnly,
            max_concurrent: None,
            sanitize_empty_tools: false,
        }
    }

    fn zai(openai: Option<&str>, base: Option<&str>) -> CredentialConfig {
        credential_of(
            "zai",
            ProviderKind::Zai,
            AuthConfig::Bearer { value: "x".into() },
            base,
            openai,
        )
    }

    fn claude_oauth() -> CredentialConfig {
        credential_of(
            "claude",
            ProviderKind::Anthropic,
            AuthConfig::AnthropicOAuth {
                access_token: "sk-ant-oat01-x".to_string(),
                refresh_token: "r".to_string(),
                expires_at_ms: 0,
            },
            None,
            None,
        )
    }

    #[test]
    fn minimax_credential_builds_dual_capable_leaf() {
        let p = build_credential_leaf(
            &credential_of(
                "mm",
                ProviderKind::Minimax,
                AuthConfig::Bearer { value: "k".into() },
                Some("https://api.minimax.io/anthropic"),
                Some("https://api.minimax.io/v1"),
            ),
            reqwest::Client::new(),
        )
        .unwrap();
        let sup = p.supported_formats();
        assert!(sup.anthropic && sup.openai);
    }

    #[test]
    fn codex_auto_prefers_tokens_the_proxy_refreshed() {
        super::super::codex_auto::store(
            "codex-auto-builder-test",
            super::super::codex_auto::CachedTokens {
                access_token: "cached".into(),
                refresh_token: "rt".into(),
                expires_at_ms: u64::MAX / 2,
            },
        );
        match auth_header("codex-auto-builder-test", &AuthConfig::CodexAuto).unwrap() {
            AuthHeader::OAuth { access_token, .. } => assert_eq!(access_token, "cached"),
            _ => panic!("expected OAuth"),
        }
    }

    fn credential(name: &str, mode: ProviderMode) -> CredentialConfig {
        CredentialConfig {
            mode,
            ..credential_of(
                name,
                ProviderKind::DeepSeek,
                AuthConfig::Bearer { value: "k".into() },
                None,
                Some("https://api.deepseek.com/v1"),
            )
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
    fn disabled_credential_without_urls_does_not_fail_the_build() {
        let mut off = credential("off", ProviderMode::Disabled);
        off.openai_base_url = None;
        assert!(build_list(&[credential("on", ProviderMode::Enabled), off], &[]).is_ok());
    }

    #[test]
    fn derive_monitor_base_url_strips_path_from_openai_url() {
        let url = derive_monitor_base_url(&zai(Some("https://api.z.ai/api/coding/paas/v4"), None));
        assert_eq!(url, "https://api.z.ai");
    }

    #[test]
    fn derive_monitor_base_url_falls_back_to_base_url() {
        let url = derive_monitor_base_url(&zai(None, Some("http://localhost:1234/v1")));
        assert_eq!(url, "http://localhost:1234");
    }

    #[test]
    fn derive_monitor_base_url_handles_url_with_no_path() {
        let url = derive_monitor_base_url(&zai(Some("https://api.z.ai"), None));
        assert_eq!(url, "https://api.z.ai");
    }

    #[test]
    fn derive_monitor_base_url_defaults_when_unset() {
        let url = derive_monitor_base_url(&zai(None, None));
        assert_eq!(url, "https://api.z.ai");
    }

    fn empty_config() -> Config {
        Config {
            port: 0,
            proxy_db: std::path::PathBuf::new(),
            pricing_db: std::path::PathBuf::new(),
            credentials: vec![],
            models: vec![],
            affinity: Default::default(),
            quota: vec![],
            router: Default::default(),
        }
    }

    fn codex(name: &str, mode: ProviderMode) -> CredentialConfig {
        CredentialConfig {
            mode,
            ..credential_of(
                name,
                ProviderKind::Codex,
                AuthConfig::Bearer {
                    value: "token".into(),
                },
                None,
                Some("https://example.test/backend-api/codex"),
            )
        }
    }

    #[test]
    fn build_account_usage_excludes_disabled_credential() {
        let config = Config {
            credentials: vec![
                codex("on", ProviderMode::Enabled),
                codex("off", ProviderMode::Disabled),
            ],
            ..empty_config()
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        assert!(adapters.contains_key("on"));
        assert!(
            !adapters.contains_key("off"),
            "disabled credentials must not appear in the account-usage map"
        );
    }

    #[test]
    fn live_account_usage_drops_credential_when_disabled() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        config.write().unwrap().credentials.push(claude_oauth());
        let live = LiveAccountUsage::new(config.clone());
        assert!(live.adapters().contains_key("claude"));

        // Toggle it off at runtime, as the admin API does.
        config.write().unwrap().credentials[0].mode = ProviderMode::Disabled;
        assert!(!live.adapters().contains_key("claude"));
    }

    #[test]
    fn live_account_usage_keeps_a_credential_parked_in_monitor_mode() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        config.write().unwrap().credentials.push(claude_oauth());
        let live = LiveAccountUsage::new(config.clone());
        assert!(live.adapters().contains_key("claude"));

        config.write().unwrap().credentials[0].mode = ProviderMode::Monitor;
        assert!(
            live.adapters().contains_key("claude"),
            "monitor mode exists to keep watching the account, so the adapter must stay"
        );
    }

    #[test]
    fn build_account_usage_maps_codex_to_supported_adapter() {
        let config = Config {
            credentials: vec![codex("codex-main", ProviderMode::Enabled)],
            ..empty_config()
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        let adapter = adapters.get("codex-main").expect("codex adapter exists");
        assert!(
            adapter.fetch_usage().is_some(),
            "Codex should not use NoopAccountUsage"
        );
    }

    #[test]
    fn build_account_usage_maps_opencode_go_to_supported_adapter() {
        let config = Config {
            credentials: vec![credential_of(
                "opencode_go",
                ProviderKind::OpencodeGo,
                AuthConfig::ApiKey {
                    value: "key-123".to_string(),
                },
                None,
                // Unroutable port: the call fails immediately, so the adapter
                // reports an error instead of reaching the real gateway.
                Some("http://127.0.0.1:1/v1"),
            )],
            ..empty_config()
        };
        let adapters = build_account_usage(Arc::new(std::sync::RwLock::new(config)));
        let adapter = adapters.get("opencode_go").expect("adapter exists");
        assert!(
            adapter.fetch_usage().is_some(),
            "OpenCode Go should not use NoopAccountUsage"
        );
    }

    #[test]
    fn live_account_usage_picks_up_credential_added_at_runtime() {
        let config = Arc::new(std::sync::RwLock::new(empty_config()));
        let live = LiveAccountUsage::new(config.clone());
        assert!(live.adapters().is_empty());

        config.write().unwrap().credentials.push(claude_oauth());
        assert!(
            live.adapters().contains_key("claude"),
            "credential added at runtime must appear in the account-usage map"
        );
    }

    #[test]
    fn live_account_usage_reuses_adapters_while_credential_set_is_stable() {
        let mut config = empty_config();
        config.credentials.push(claude_oauth());
        let live = LiveAccountUsage::new(Arc::new(std::sync::RwLock::new(config)));

        let first = live.adapters();
        let second = live.adapters();
        assert!(
            Arc::ptr_eq(first.get("claude").unwrap(), second.get("claude").unwrap()),
            "adapter instances must be reused when the credential set is unchanged"
        );
    }
}
