//! Admin control-plane use cases — read status, view/edit config, list recent
//! requests, ping a configured provider. Bound to `/admin/*` routes by the
//! framework ring; isolated here so they remain testable without an HTTP
//! transport.

use crate::application::errors::ProxyError;
use crate::application::ports::{
    ConfigRepository, QuotaPort, RequestLogReadPort, UpstreamResponse,
};
use crate::config::{
    AffinityConfig, AuthConfig, Config, MatchSpec, ProviderConfig, ProviderKind, ProviderMode,
    QuotaRule, RoutingRule,
};
use crate::domain::RequestRow;
use axum::http::HeaderMap;
use bytes::Bytes;
use proxy_admin_api::{
    AffinityPayload, AuthPayload, ConfigPayload, MatchPayload, ModelAliasPayload,
    ModelBreakdownItemDto, ModelTargetPayload, ModelsSectionPayload, ProviderPayload,
    ProviderUpdateRequest, QuotaPayload, QuotaSectionPayload, RecentRequestItem,
    RecentRequestsResponse, RoutingRulePayload, RoutingSectionPayload, SettingsPayload,
    StatusResponse, TestProviderResponse,
};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

// ---- GetStatus ----

pub struct GetStatus {
    read: Arc<dyn RequestLogReadPort>,
    started_at_ms: i64,
    config: Arc<RwLock<Config>>,
    managed_by_container: bool,
}

impl GetStatus {
    pub fn new(
        read: Arc<dyn RequestLogReadPort>,
        started_at_ms: i64,
        config: Arc<RwLock<Config>>,
        managed_by_container: bool,
    ) -> Self {
        Self {
            read,
            started_at_ms,
            config,
            managed_by_container,
        }
    }

    pub fn execute(&self) -> Result<StatusResponse, ProxyError> {
        let total = self.read.total_count()?;
        let by_provider = self.read.count_by_provider()?;
        let by_status = self.read.count_by_status()?;
        let translations = self.read.count_translations()?;
        let now_ms = now_epoch_ms();
        let uptime_seconds = ((now_ms - self.started_at_ms) / 1000).max(0) as u64;
        let cfg = self.config.read().expect("config rwlock poisoned");
        Ok(StatusResponse {
            started_at_ms: self.started_at_ms,
            uptime_seconds,
            total_requests: total,
            requests_by_provider: by_provider,
            requests_by_status: by_status,
            affinity: proxy_admin_api::AffinityStatus {
                enabled: cfg.affinity.enabled,
                headers: cfg.affinity.headers.clone(),
            },
            translations_completed: translations.completed,
            translations_failed: translations.failed,
            translation_directions: translations.by_direction,
            managed_by_container: self.managed_by_container,
        })
    }
}

// ---- GetConfig ----

pub struct GetConfig {
    config: Arc<RwLock<Config>>,
}

impl GetConfig {
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self { config }
    }

    pub fn execute(&self) -> Result<ConfigPayload, ProxyError> {
        let cfg = self.config.read().expect("config rwlock poisoned");
        Ok(config_to_payload(&cfg))
    }

    /// The live config handle, for read-only data-plane use cases.
    pub fn config(&self) -> Arc<RwLock<Config>> {
        self.config.clone()
    }
}

// ---- GetRecentRequests ----

pub struct GetRecentRequests {
    read: Arc<dyn RequestLogReadPort>,
    default_limit: u32,
}

impl GetRecentRequests {
    pub fn new(read: Arc<dyn RequestLogReadPort>) -> Self {
        Self {
            read,
            default_limit: 50,
        }
    }

    pub fn execute(
        &self,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<RecentRequestsResponse, ProxyError> {
        let n = limit.unwrap_or(self.default_limit).clamp(1, 500);
        let o = offset.unwrap_or(0);
        let rows = self.read.recent(n, o)?;
        let total_count = self.read.total_count()?;
        Ok(RecentRequestsResponse {
            items: rows.into_iter().map(row_to_dto).collect(),
            total_count,
        })
    }
}

// ---- GetUsageSummary ----

pub struct GetUsageSummary {
    read: Arc<dyn RequestLogReadPort>,
}

impl GetUsageSummary {
    pub fn new(read: Arc<dyn RequestLogReadPort>) -> Self {
        Self { read }
    }

    pub fn execute(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<proxy_admin_api::UsageSummaryResponse, ProxyError> {
        if from_ms > to_ms {
            return Err(ProxyError::BadRequest("from must be <= to".into()));
        }
        let s = self.read.summarize(from_ms, to_ms)?;
        Ok(proxy_admin_api::UsageSummaryResponse {
            from_ms: s.from_ms,
            to_ms: s.to_ms,
            daily: s
                .daily
                .into_iter()
                .map(|d| proxy_admin_api::DailyUsageRow {
                    date: d.date,
                    requests: d.requests,
                    input_tokens: d.input_tokens,
                    output_tokens: d.output_tokens,
                    cache_read_tokens: d.cache_read_tokens,
                    cache_creation_tokens: d.cache_creation_tokens,
                    cost_usd: d.cost_usd,
                })
                .collect(),
            models: s
                .models
                .into_iter()
                .map(|m| proxy_admin_api::ModelUsageRow {
                    model: m.model,
                    provider: m.provider,
                    requests: m.requests,
                    input_tokens: m.input_tokens,
                    output_tokens: m.output_tokens,
                    cache_read_tokens: m.cache_read_tokens,
                    cache_creation_tokens: m.cache_creation_tokens,
                    cost_usd: m.cost_usd,
                })
                .collect(),
        })
    }
}

// ---- UpdateConfig ----

pub struct UpdateConfig {
    config: Arc<RwLock<Config>>,
    config_repo: Arc<dyn ConfigRepository>,
    live: Arc<crate::adapters::providers::LiveProvider>,
    http: reqwest::Client,
}

impl UpdateConfig {
    pub fn new(
        config: Arc<RwLock<Config>>,
        config_repo: Arc<dyn ConfigRepository>,
        live: Arc<crate::adapters::providers::LiveProvider>,
        http: reqwest::Client,
    ) -> Self {
        Self {
            config,
            config_repo,
            live,
            http,
        }
    }

    /// Validate, persist to the config repository, swap in-memory config,
    /// then rebuild the live provider tree so subsequent requests use the new
    /// config without requiring a daemon restart.
    pub fn execute(&self, payload: ConfigPayload) -> Result<(), ProxyError> {
        let mut slot = self.config.write().expect("config rwlock poisoned");
        commit_locked(
            &mut slot,
            payload,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
        )
    }
}

/// Turn `payload` into a `Config`, validate, persist, hot-reload, then swap
/// it into `slot`. Callers hold the config write lock for the whole call so a
/// background token refresh can't interleave between read and commit.
///
/// A reload failure is surfaced to the caller; the persisted config is
/// already updated but the live provider (and `slot`) keep the previous one.
fn commit_locked(
    slot: &mut Config,
    payload: ConfigPayload,
    repo: &dyn ConfigRepository,
    live: &crate::adapters::providers::LiveProvider,
    http: &reqwest::Client,
) -> Result<(), ProxyError> {
    let proxy_db = payload
        .proxy_db
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| slot.proxy_db.clone());
    let pricing_db = payload
        .pricing_db
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| slot.pricing_db.clone());
    let new_cfg = payload_to_config(payload, proxy_db, pricing_db, slot)?;
    new_cfg
        .validate()
        .map_err(|e| ProxyError::BadRequest(format!("{e}")))?;
    repo.save(&new_cfg)
        .map_err(|e| ProxyError::BadRequest(format!("{e}")))?;
    live.reload(&new_cfg, http.clone())
        .map_err(|e| ProxyError::BadRequest(format!("provider rebuild: {e}")))?;
    *slot = new_cfg;
    Ok(())
}

/// Set `provider`'s auth, persist, and hot-reload — all under one config write
/// guard so no other writer (background refresh, config patch) can interleave.
/// The in-memory auth is updated even if the save or reload then fails, as
/// before this was serialized.
fn commit_provider_auth(
    config: &RwLock<Config>,
    repo: &dyn ConfigRepository,
    live: &crate::adapters::providers::LiveProvider,
    http: &reqwest::Client,
    provider: &str,
    auth: AuthConfig,
) -> Result<ConfigPayload, String> {
    let mut cur = config.write().expect("config rwlock poisoned");
    let prov = cur
        .providers
        .iter_mut()
        .find(|p| p.name == provider)
        .ok_or_else(|| format!("provider '{provider}' not in current config"))?;
    prov.auth = auth;
    repo.save(&cur).map_err(|e| format!("save config: {e}"))?;
    live.reload(&cur, http.clone())
        .map_err(|e| format!("provider rebuild: {e}"))?;
    Ok(config_to_payload(&cur))
}

// ---- PatchConfig ----

/// One section-scoped change to the config.
#[derive(Debug, Clone)]
pub enum ConfigPatch {
    CreateProvider(ProviderPayload),
    UpdateProvider {
        name: String,
        req: ProviderUpdateRequest,
    },
    DeleteProvider(String),
    Routing(RoutingSectionPayload),
    Quota(QuotaSectionPayload),
    Models(ModelsSectionPayload),
    Settings(SettingsPayload),
}

/// Applies a `ConfigPatch` to the *current* config under the write lock, so
/// sections the client didn't touch (notably OAuth tokens refreshed in the
/// background) are never overwritten by a stale client copy.
pub struct PatchConfig {
    config: Arc<RwLock<Config>>,
    config_repo: Arc<dyn ConfigRepository>,
    live: Arc<crate::adapters::providers::LiveProvider>,
    http: reqwest::Client,
}

impl PatchConfig {
    pub fn new(
        config: Arc<RwLock<Config>>,
        config_repo: Arc<dyn ConfigRepository>,
        live: Arc<crate::adapters::providers::LiveProvider>,
        http: reqwest::Client,
    ) -> Self {
        Self {
            config,
            config_repo,
            live,
            http,
        }
    }

    /// Apply `patch` and return the config as it stands after the change.
    pub fn execute(&self, patch: ConfigPatch) -> Result<ConfigPayload, ProxyError> {
        let mut slot = self.config.write().expect("config rwlock poisoned");
        let mut payload = config_to_payload(&slot);
        apply_patch(&mut payload, patch)?;
        commit_locked(
            &mut slot,
            payload,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
        )?;
        Ok(config_to_payload(&slot))
    }
}

fn apply_patch(payload: &mut ConfigPayload, patch: ConfigPatch) -> Result<(), ProxyError> {
    match patch {
        ConfigPatch::CreateProvider(provider) => {
            if payload.providers.iter().any(|p| p.name == provider.name) {
                return Err(ProxyError::BadRequest(format!(
                    "provider '{}' already exists",
                    provider.name
                )));
            }
            payload.providers.push(provider);
        }
        ConfigPatch::UpdateProvider { name, req } => {
            if req.provider.name != name {
                return Err(ProxyError::BadRequest(format!(
                    "cannot rename provider '{name}' to '{}'",
                    req.provider.name
                )));
            }
            let slot = payload
                .providers
                .iter_mut()
                .find(|p| p.name == name)
                .ok_or_else(|| ProxyError::BadRequest(format!("provider '{name}' not found")))?;
            let mut provider = req.provider;
            // Changing the auth *type* always replaces the auth block;
            // `keep_stored_auth` only protects same-type secrets (e.g.
            // refreshed OAuth tokens) from a stale client copy.
            if req.keep_stored_auth
                && std::mem::discriminant(&provider.auth) == std::mem::discriminant(&slot.auth)
            {
                provider.auth = std::mem::take(&mut slot.auth);
            }
            *slot = provider;
        }
        ConfigPatch::DeleteProvider(name) => {
            let idx = payload
                .providers
                .iter()
                .position(|p| p.name == name)
                .ok_or_else(|| ProxyError::BadRequest(format!("provider '{name}' not found")))?;
            if let Some(i) = payload
                .routing
                .iter()
                .position(|r| r.provider == name || r.fallback.contains(&name))
            {
                return Err(ProxyError::BadRequest(format!(
                    "provider '{name}' is referenced by routing rule {i}"
                )));
            }
            if let Some(i) = payload.quota.iter().position(|q| q.provider == name) {
                return Err(ProxyError::BadRequest(format!(
                    "provider '{name}' is referenced by quota rule {i}"
                )));
            }
            if let Some(m) = payload
                .models
                .iter()
                .flatten()
                .find(|m| m.targets.iter().any(|t| t.provider == name))
            {
                return Err(ProxyError::BadRequest(format!(
                    "provider '{name}' is referenced by model '{}'",
                    m.name
                )));
            }
            payload.providers.remove(idx);
        }
        ConfigPatch::Routing(section) => {
            payload.routing = section.routing;
            payload.affinity = section.affinity;
            if let Some(router) = section.router {
                payload.router = Some(router);
            }
        }
        ConfigPatch::Quota(section) => {
            payload.quota = section.quota;
        }
        ConfigPatch::Models(section) => {
            payload.models = Some(section.models);
        }
        ConfigPatch::Settings(settings) => {
            payload.port = settings.port;
            if settings.proxy_db.is_some() {
                payload.proxy_db = settings.proxy_db;
            }
            if settings.pricing_db.is_some() {
                payload.pricing_db = settings.pricing_db;
            }
        }
    }
    Ok(())
}

// ---- TestProvider ----

pub struct TestProvider {
    config: Arc<RwLock<Config>>,
    http: reqwest::Client,
}

impl TestProvider {
    pub fn new(config: Arc<RwLock<Config>>, http: reqwest::Client) -> Self {
        Self { config, http }
    }

    pub async fn execute(&self, name: &str, model: &str) -> TestProviderResponse {
        // Build a one-off leaf from the *current* config so test reflects
        // the latest credentials, not a cached snapshot taken at startup.
        let prov = {
            let cfg = self.config.read().expect("config rwlock poisoned");
            let pcfg = match cfg.providers.iter().find(|p| p.name == name) {
                Some(p) => p.clone(),
                None => {
                    return TestProviderResponse {
                        success: false,
                        status_code: None,
                        latency_ms: 0,
                        error: Some(format!("provider '{name}' is not configured")),
                    };
                }
            };
            match crate::adapters::providers::build_leaf(&pcfg, self.http.clone()) {
                Ok(p) => p,
                Err(e) => {
                    return TestProviderResponse {
                        success: false,
                        status_code: None,
                        latency_ms: 0,
                        error: Some(format!("{e}")),
                    };
                }
            }
        };
        let body_json = serde_json::json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{"role": "user", "content": "ping"}],
            "stream": false,
        });
        let body = Bytes::from(body_json.to_string());
        let start = std::time::Instant::now();
        let result = prov
            .forward("/v1/messages", &HeaderMap::new(), body, false)
            .await;
        let latency_ms = start.elapsed().as_millis() as u64;
        match result {
            Ok(UpstreamResponse::Buffered { status, .. }) => TestProviderResponse {
                success: (200..300).contains(&status),
                status_code: Some(status),
                latency_ms,
                error: None,
            },
            Ok(UpstreamResponse::Streaming { status, .. }) => TestProviderResponse {
                success: (200..300).contains(&status),
                status_code: Some(status),
                latency_ms,
                error: None,
            },
            Err(e) => TestProviderResponse {
                success: false,
                status_code: None,
                latency_ms,
                error: Some(format!("{e}")),
            },
        }
    }
}

// ---- OAuth (Anthropic) ----

pub struct StartAnthropicOAuth {
    sessions: Arc<crate::adapters::oauth::OAuthSessionStore>,
}

impl StartAnthropicOAuth {
    pub fn new(sessions: Arc<crate::adapters::oauth::OAuthSessionStore>) -> Self {
        Self { sessions }
    }

    pub fn execute(&self) -> proxy_admin_api::StartOAuthResponse {
        let codes = crate::adapters::oauth::generate_pkce();
        let url = crate::adapters::oauth::build_authorize_url(&codes);
        let state_id = codes.state.clone();
        self.sessions.insert(codes);
        proxy_admin_api::StartOAuthResponse {
            user_code: None,
            authorization_url: url,
            state_id,
        }
    }
}

pub struct CompleteAnthropicOAuth {
    sessions: Arc<crate::adapters::oauth::OAuthSessionStore>,
    http: reqwest::Client,
    config: Arc<RwLock<Config>>,
    config_repo: Arc<dyn ConfigRepository>,
    live: Arc<crate::adapters::providers::LiveProvider>,
}

// ---- Device login (Meta Muse Code) ----

/// Begins a Muse Code device login: asks Meta for a user code the user
/// approves in the browser with their web account.
pub struct StartMuseLogin {
    sessions: Arc<crate::adapters::oauth::muse::MuseSessionStore>,
    endpoints: crate::adapters::oauth::muse::MuseEndpoints,
    http: reqwest::Client,
}

impl StartMuseLogin {
    pub fn new(
        sessions: Arc<crate::adapters::oauth::muse::MuseSessionStore>,
        endpoints: crate::adapters::oauth::muse::MuseEndpoints,
        http: reqwest::Client,
    ) -> Self {
        Self {
            sessions,
            endpoints,
            http,
        }
    }

    /// `Err` carries a user-facing reason (Meta unreachable or refusing).
    pub async fn execute(&self) -> Result<proxy_admin_api::StartOAuthResponse, String> {
        let auth = crate::adapters::oauth::muse::start_device(&self.http, &self.endpoints)
            .await
            .map_err(|e| e.to_string())?;
        let state_id = self.sessions.insert(&auth);
        Ok(proxy_admin_api::StartOAuthResponse {
            authorization_url: auth.verification_url,
            state_id,
            user_code: Some(auth.user_code),
        })
    }
}

/// Checks a started Muse login once. When approved, mints the subscription's
/// API key and stores it on the named provider as `bearer`.
pub struct CompleteMuseLogin {
    sessions: Arc<crate::adapters::oauth::muse::MuseSessionStore>,
    endpoints: crate::adapters::oauth::muse::MuseEndpoints,
    http: reqwest::Client,
    config: Arc<RwLock<Config>>,
    config_repo: Arc<dyn ConfigRepository>,
    live: Arc<crate::adapters::providers::LiveProvider>,
}

impl CompleteMuseLogin {
    pub fn new(
        sessions: Arc<crate::adapters::oauth::muse::MuseSessionStore>,
        endpoints: crate::adapters::oauth::muse::MuseEndpoints,
        http: reqwest::Client,
        config: Arc<RwLock<Config>>,
        config_repo: Arc<dyn ConfigRepository>,
        live: Arc<crate::adapters::providers::LiveProvider>,
    ) -> Self {
        Self {
            sessions,
            endpoints,
            http,
            config,
            config_repo,
            live,
        }
    }

    pub async fn execute(
        &self,
        req: proxy_admin_api::CompleteOAuthRequest,
    ) -> proxy_admin_api::CompleteOAuthResponse {
        use crate::adapters::oauth::muse::{PollOutcome, mint_key, poll_token};

        let fail = |error: String| proxy_admin_api::CompleteOAuthResponse {
            success: false,
            error: Some(error),
            config: None,
            pending: false,
        };
        if !self
            .config
            .read()
            .expect("config rwlock poisoned")
            .providers
            .iter()
            .any(|p| p.name == req.provider_name)
        {
            return fail(format!(
                "provider '{}' not in current config",
                req.provider_name
            ));
        }
        let device_code = match self.sessions.device_code(&req.state_id) {
            Ok(c) => c,
            Err(e) => return fail(e.to_string()),
        };
        let account_token = match poll_token(&self.http, &self.endpoints, &device_code).await {
            Ok(PollOutcome::Approved(t)) => t,
            Ok(PollOutcome::Pending) => {
                return proxy_admin_api::CompleteOAuthResponse {
                    success: false,
                    error: Some("not approved yet — approve in the browser, then retry".into()),
                    config: None,
                    pending: true,
                };
            }
            Err(e) => {
                self.sessions.remove(&req.state_id);
                return fail(e.to_string());
            }
        };
        // The device code is spent once approved, whatever the mint does.
        self.sessions.remove(&req.state_id);
        let key = match mint_key(&self.http, &self.endpoints, &account_token).await {
            Ok(k) => k,
            Err(e) => return fail(e.to_string()),
        };

        // Persist the minted key as Bearer auth and reload, all under one
        // config write guard.
        let auth = AuthConfig::Bearer { value: key };
        match commit_provider_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.provider_name,
            auth,
        ) {
            Ok(payload) => proxy_admin_api::CompleteOAuthResponse {
                pending: false,
                success: true,
                error: None,
                config: Some(payload),
            },
            Err(e) => fail(e),
        }
    }
}

// ---- OAuth (OpenAI / Codex) ----

pub struct StartOpenAiOAuth {
    #[allow(dead_code)]
    sessions: Arc<crate::adapters::oauth::openai::OAuthSessionStore>,
}

impl StartOpenAiOAuth {
    pub fn new(sessions: Arc<crate::adapters::oauth::openai::OAuthSessionStore>) -> Self {
        Self { sessions }
    }

    pub fn execute(&self) -> proxy_admin_api::StartOAuthResponse {
        // For OpenAI Codex, tokens come from `~/.codex/auth.json` (written
        // by `codex login`). The user doesn't need a browser redirect —
        // they just need to run `codex login` once, then press Enter in
        // the TUI to read the cached tokens.
        let msg = match crate::adapters::oauth::openai::read_auth_json() {
            Ok(_) => "Found ~/.codex/auth.json — press Enter to use cached Codex token.",
            Err(_) => "No ~/.codex/auth.json found. Run `codex login` in your terminal first.",
        };
        proxy_admin_api::StartOAuthResponse {
            user_code: None,
            authorization_url: msg.to_string(),
            state_id: String::new(),
        }
    }
}

pub struct CompleteOpenAiOAuth {
    #[allow(dead_code)]
    sessions: Arc<crate::adapters::oauth::openai::OAuthSessionStore>,
    http: reqwest::Client,
    config: Arc<RwLock<Config>>,
    config_repo: Arc<dyn ConfigRepository>,
    live: Arc<crate::adapters::providers::LiveProvider>,
}

impl CompleteOpenAiOAuth {
    pub fn new(
        sessions: Arc<crate::adapters::oauth::openai::OAuthSessionStore>,
        http: reqwest::Client,
        config: Arc<RwLock<Config>>,
        config_repo: Arc<dyn ConfigRepository>,
        live: Arc<crate::adapters::providers::LiveProvider>,
    ) -> Self {
        Self {
            sessions,
            http,
            config,
            config_repo,
            live,
        }
    }

    pub async fn execute(
        &self,
        req: proxy_admin_api::CompleteOAuthRequest,
    ) -> proxy_admin_api::CompleteOAuthResponse {
        // Read tokens directly from `~/.codex/auth.json` (cached by `codex login`).
        let tokens = match crate::adapters::oauth::openai::read_auth_json() {
            Ok(t) => t,
            Err(e) => {
                return proxy_admin_api::CompleteOAuthResponse {
                    pending: false,
                    success: false,
                    error: Some(format!("{e}")),
                    config: None,
                };
            }
        };

        let expires_at_ms = {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let expires_in_ms = tokens.expires_in.unwrap_or(3600) * 1000;
            now_ms + expires_in_ms
        };
        let auth = AuthConfig::OpenAiOAuth {
            access_token: tokens.access_token.clone(),
            refresh_token: tokens.refresh_token.clone().unwrap_or_default(),
            expires_at_ms,
        };
        // Persist and hot-reload under the same write guard so the new token
        // is used immediately and can't interleave with other config writers.
        match commit_provider_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.provider_name,
            auth,
        ) {
            Ok(payload) => proxy_admin_api::CompleteOAuthResponse {
                pending: false,
                success: true,
                error: None,
                config: Some(payload),
            },
            Err(e) => proxy_admin_api::CompleteOAuthResponse {
                pending: false,
                success: false,
                error: Some(e),
                config: None,
            },
        }
    }
}

impl CompleteAnthropicOAuth {
    pub fn new(
        sessions: Arc<crate::adapters::oauth::OAuthSessionStore>,
        http: reqwest::Client,
        config: Arc<RwLock<Config>>,
        config_repo: Arc<dyn ConfigRepository>,
        live: Arc<crate::adapters::providers::LiveProvider>,
    ) -> Self {
        Self {
            sessions,
            http,
            config,
            config_repo,
            live,
        }
    }

    pub async fn execute(
        &self,
        req: proxy_admin_api::CompleteOAuthRequest,
    ) -> proxy_admin_api::CompleteOAuthResponse {
        let codes = match self.sessions.take(&req.state_id) {
            Some(c) => c,
            None => {
                return proxy_admin_api::CompleteOAuthResponse {
                    pending: false,
                    success: false,
                    error: Some("unknown or expired state_id".into()),
                    config: None,
                };
            }
        };
        // Tolerate users pasting the full `code#state` string Anthropic
        // displays — strip everything from `#` onward. The locally generated
        // `state` is what we actually send to the token endpoint, since it
        // matches what Anthropic echoes back.
        let trimmed = req.code.trim();
        let code = trimmed.split('#').next().unwrap_or(trimmed);
        let tokens = match crate::adapters::oauth::exchange_code(
            &self.http,
            code,
            &codes.state,
            &codes.verifier,
        )
        .await
        {
            Ok(t) => t,
            Err(e) => {
                return proxy_admin_api::CompleteOAuthResponse {
                    pending: false,
                    success: false,
                    error: Some(format!("{e}")),
                    config: None,
                };
            }
        };
        // Compute expires_at_ms: now + expires_in (default 8 hours).
        let expires_at_ms = {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let expires_in_ms = tokens.expires_in.unwrap_or(28800) * 1000;
            now_ms + expires_in_ms
        };
        let auth = AuthConfig::AnthropicOAuth {
            access_token: tokens.access_token.clone(),
            refresh_token: tokens.refresh_token.clone().unwrap_or_default(),
            expires_at_ms,
        };
        // Persist and hot-reload under the same write guard so the new token
        // is used immediately and can't interleave with other config writers.
        match commit_provider_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.provider_name,
            auth,
        ) {
            Ok(payload) => proxy_admin_api::CompleteOAuthResponse {
                pending: false,
                success: true,
                error: None,
                config: Some(payload),
            },
            Err(e) => proxy_admin_api::CompleteOAuthResponse {
                pending: false,
                success: false,
                error: Some(e),
                config: None,
            },
        }
    }
}

// ---- GetQuotaStatus ----

pub struct GetQuotaStatus {
    quota: Arc<dyn QuotaPort>,
}

impl GetQuotaStatus {
    pub fn new(quota: Arc<dyn QuotaPort>) -> Self {
        Self { quota }
    }

    pub fn execute(&self) -> proxy_admin_api::QuotaStatusListDto {
        let snapshots = self.quota.snapshot();
        proxy_admin_api::QuotaStatusListDto {
            quotas: snapshots.into_iter().map(snapshot_to_dto).collect(),
        }
    }
}

fn snapshot_to_dto(s: crate::domain::quota::QuotaSnapshot) -> proxy_admin_api::QuotaStatusDto {
    let window_str = match s.config.window {
        crate::domain::quota::QuotaWindow::Rolling { duration_ms } => {
            let secs = duration_ms / 1000;
            if secs > 0 && secs % (24 * 3600) == 0 {
                format!("rolling:{}d", secs / 86400)
            } else if secs > 0 && secs % 3600 == 0 {
                format!("rolling:{}h", secs / 3600)
            } else if secs > 0 && secs % 60 == 0 {
                format!("rolling:{}m", secs / 60)
            } else {
                format!("rolling:{secs}s")
            }
        }
        crate::domain::quota::QuotaWindow::Calendar { unit } => match unit {
            crate::domain::quota::CalendarUnit::Minute => "calendar:minute".into(),
            crate::domain::quota::CalendarUnit::Hour => "calendar:hour".into(),
            crate::domain::quota::CalendarUnit::Day => "calendar:day".into(),
        },
    };

    let warn_pct = s.config.warn_pct;
    let mk = |used: u64, max: Option<u64>| {
        let pct = if let Some(m) = max {
            if m > 0 {
                ((used as u128 * 100) / m as u128).min(100) as u8
            } else {
                0
            }
        } else {
            0
        };
        let state = match max {
            None => proxy_admin_api::QuotaMetricState::Unconfigured,
            Some(m) if used >= m => proxy_admin_api::QuotaMetricState::Rejecting,
            Some(_) if pct >= warn_pct => proxy_admin_api::QuotaMetricState::Warn,
            _ => proxy_admin_api::QuotaMetricState::Ok,
        };
        proxy_admin_api::QuotaMetricDto {
            used,
            max,
            pct,
            state,
        }
    };

    proxy_admin_api::QuotaStatusDto {
        provider: s.config.provider.clone(),
        window: window_str,
        window_resets_in_ms: s.next_boundary_ms,
        requests: mk(s.totals.requests, s.config.max_requests),
        input_tokens: mk(s.totals.input_tokens, s.config.max_input_tokens),
        output_tokens: mk(s.totals.output_tokens, s.config.max_output_tokens),
    }
}

// ---- helpers (DTO ↔ domain mapping) ----

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn row_to_dto(r: RequestRow) -> RecentRequestItem {
    RecentRequestItem {
        id: r.id,
        started_at_ms: r.started_at_ms,
        finished_at_ms: r.finished_at_ms,
        provider: r.provider,
        model: r.model,
        status: r.status,
        input_tokens: r.input_tokens,
        output_tokens: r.output_tokens,
        cache_read_tokens: r.cache_read_tokens,
        cache_creation_tokens: r.cache_creation_tokens,
        cost_usd: r.cost_usd,
        error_message: r.error_message,
        translation_direction: r.translation_direction,
        upstream_model: r.upstream_model,
    }
}

fn config_to_payload(c: &Config) -> ConfigPayload {
    ConfigPayload {
        port: c.port,
        providers: c
            .providers
            .iter()
            .map(|p| ProviderPayload {
                name: p.name.clone(),
                kind: kind_to_str(p.kind).into(),
                mode: Some(p.mode.as_str().to_string()),
                enabled: p.mode.is_routable(),
                auth: auth_to_payload(&p.auth),
                anthropic_base_url: p.anthropic_base_url.clone(),
                openai_base_url: p.openai_base_url.clone(),
                thinking_level: Some(p.thinking_level.as_str().to_string()),
                thinking_force: Some(p.thinking_force),
                thinking_mode: Some(match p.thinking_mode {
                    crate::config::ThinkingMode::SplitOnly => "split_only".to_string(),
                    crate::config::ThinkingMode::StripAll => "strip_all".to_string(),
                }),
                format_mode: Some(match p.format_mode {
                    crate::config::FormatMode::Both => "both".to_string(),
                    crate::config::FormatMode::Anthropic => "anthropic".to_string(),
                    crate::config::FormatMode::OpenAi => "openai".to_string(),
                }),
                max_concurrent: p.max_concurrent,
                sanitize_empty_tools: Some(p.sanitize_empty_tools),
                model_formats: p.model_formats.clone(),
            })
            .collect(),
        routing: c
            .routing
            .iter()
            .map(|r| RoutingRulePayload {
                r#match: MatchPayload {
                    model: r.match_spec.model.clone(),
                },
                provider: r.provider.clone(),
                fallback: r.fallback.clone(),
                strategy: strategy_to_payload(r.strategy),
                priority: r.priority,
            })
            .collect(),
        quota: c
            .quota
            .iter()
            .map(|q| QuotaPayload {
                provider: q.provider.clone(),
                window: q.window.clone(),
                max_requests: q.max_requests,
                max_input_tokens: q.max_input_tokens,
                max_output_tokens: q.max_output_tokens,
                warn_pct: q.warn_pct,
            })
            .collect(),
        affinity: AffinityPayload {
            enabled: c.affinity.enabled,
            headers: c.affinity.headers.clone(),
        },
        proxy_db: c.proxy_db.to_str().map(|s| s.to_owned()),
        pricing_db: c.pricing_db.to_str().map(|s| s.to_owned()),
        models: Some(
            c.models
                .iter()
                .map(|m| ModelAliasPayload {
                    name: m.name.clone(),
                    strategy: strategy_to_payload(m.strategy),
                    targets: m
                        .targets
                        .iter()
                        .map(|t| ModelTargetPayload {
                            provider: t.provider.clone(),
                            model: t.model.clone(),
                        })
                        .collect(),
                })
                .collect(),
        ),
        router: Some(proxy_admin_api::RouterSettingsPayload {
            num_retries: c.router.num_retries,
            request_timeout_secs: c.router.request_timeout_secs,
        }),
    }
}

fn payload_to_config(
    p: ConfigPayload,
    proxy_db: PathBuf,
    pricing_db: PathBuf,
    existing: &Config,
) -> Result<Config, ProxyError> {
    let providers = p
        .providers
        .into_iter()
        .map(|pp| {
            let kind = str_to_kind(&pp.kind)?;
            let thinking_level = match pp.thinking_level.as_deref().map(str::trim) {
                None | Some("") => crate::config::ThinkingLevel::Unset,
                Some(raw) => {
                    let parsed = crate::config::ThinkingLevel::parse(raw);
                    let offered = crate::adapters::providers::thinking::thinking_levels(kind);
                    match parsed {
                        Some(crate::config::ThinkingLevel::Unset) => {
                            crate::config::ThinkingLevel::Unset
                        }
                        Some(level) if offered.contains(&level) => level,
                        _ => {
                            let valid = offered
                                .iter()
                                .map(|l| l.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            return Err(ProxyError::BadRequest(format!(
                                "invalid thinking_level '{raw}' for provider '{}' (valid for kind '{}': unset, {valid})",
                                pp.name,
                                kind_to_str(kind),
                            )));
                        }
                    }
                }
            };
            let thinking_mode = match pp.thinking_mode.as_deref().map(str::trim) {
                None | Some("") | Some("split_only") => crate::config::ThinkingMode::SplitOnly,
                Some("strip_all") => crate::config::ThinkingMode::StripAll,
                Some(other) => {
                    return Err(ProxyError::BadRequest(format!(
                        "invalid thinking_mode '{other}' for provider '{}' (expected 'split_only' or 'strip_all')",
                        pp.name
                    )));
                }
            };
            let format_mode = match pp.format_mode.as_deref().map(str::trim) {
                None | Some("") | Some("both") => crate::config::FormatMode::Both,
                Some("anthropic") => crate::config::FormatMode::Anthropic,
                Some("openai") => crate::config::FormatMode::OpenAi,
                Some(other) => {
                    return Err(ProxyError::BadRequest(format!(
                        "invalid format_mode '{other}' for provider '{}' (expected 'both', 'anthropic' or 'openai')",
                        pp.name
                    )));
                }
            };
            // `mode` is authoritative; `enabled` is only consulted when a
            // client that predates the field omits it, so turning a provider
            // off from an older TUI still works.
            let mode = match pp.mode.as_deref().map(str::trim) {
                None | Some("") => {
                    if pp.enabled {
                        ProviderMode::Enabled
                    } else {
                        ProviderMode::Disabled
                    }
                }
                Some(m) => ProviderMode::parse(m).ok_or_else(|| {
                    ProxyError::BadRequest(format!(
                        "invalid mode '{m}' for provider '{}' (expected 'enabled', 'monitor' or 'disabled')",
                        pp.name
                    ))
                })?,
            };
            Ok(ProviderConfig {
                name: pp.name,
                kind,
                auth: payload_to_auth(pp.auth),
                anthropic_base_url: pp.anthropic_base_url,
                openai_base_url: pp.openai_base_url,
                thinking_mode,
                format_mode,
                // A stale `thinking_force: true` persisted alongside an
                // `Unset` level would stay invisible (the TUI hides the Force
                // row when there's no level) until the level was later set,
                // at which point it would silently reactivate. Force it to
                // `false` here so `Unset` always means "no override, ever".
                thinking_force: thinking_level != crate::config::ThinkingLevel::Unset
                    && pp.thinking_force.unwrap_or(false),
                thinking_level,
                max_concurrent: pp.max_concurrent,
                sanitize_empty_tools: pp.sanitize_empty_tools.unwrap_or(false),
                mode,
                model_formats: pp.model_formats,
            })
        })
        .collect::<Result<Vec<_>, ProxyError>>()?;
    let routing = p
        .routing
        .into_iter()
        .map(|rr| RoutingRule {
            match_spec: MatchSpec {
                model: rr.r#match.model,
            },
            provider: rr.provider,
            fallback: rr.fallback,
            strategy: payload_to_strategy(rr.strategy),
            priority: rr.priority,
        })
        .collect();
    let quota = p
        .quota
        .into_iter()
        .map(|qp| QuotaRule {
            provider: qp.provider,
            window: qp.window,
            max_requests: qp.max_requests,
            max_input_tokens: qp.max_input_tokens,
            max_output_tokens: qp.max_output_tokens,
            warn_pct: qp.warn_pct,
        })
        .collect();
    Ok(Config {
        port: p.port,
        proxy_db,
        pricing_db,
        providers,
        routing,
        affinity: AffinityConfig {
            enabled: p.affinity.enabled,
            headers: p.affinity.headers,
        },
        quota,
        models: match p.models {
            None => existing.models.clone(),
            Some(models) => models
                .into_iter()
                .map(|m| crate::config::ModelAlias {
                    name: m.name.trim().to_string(),
                    strategy: payload_to_strategy(m.strategy),
                    targets: m
                        .targets
                        .into_iter()
                        .map(|t| crate::config::ModelTarget {
                            provider: t.provider,
                            model: t.model.trim().to_string(),
                        })
                        .collect(),
                })
                .collect(),
        },
        router: match p.router {
            None => existing.router,
            Some(r) => crate::config::RouterSettings {
                num_retries: r.num_retries,
                request_timeout_secs: r.request_timeout_secs,
            },
        },
    })
}

fn strategy_to_payload(
    s: crate::config::RoutingStrategy,
) -> proxy_admin_api::RoutingStrategyPayload {
    match s {
        crate::config::RoutingStrategy::Failover => {
            proxy_admin_api::RoutingStrategyPayload::Failover
        }
        crate::config::RoutingStrategy::RoundRobin => {
            proxy_admin_api::RoutingStrategyPayload::RoundRobin
        }
    }
}

fn payload_to_strategy(
    s: proxy_admin_api::RoutingStrategyPayload,
) -> crate::config::RoutingStrategy {
    match s {
        proxy_admin_api::RoutingStrategyPayload::Failover => {
            crate::config::RoutingStrategy::Failover
        }
        proxy_admin_api::RoutingStrategyPayload::RoundRobin => {
            crate::config::RoutingStrategy::RoundRobin
        }
    }
}

pub(crate) fn kind_to_str(k: ProviderKind) -> &'static str {
    match k {
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Zai => "zai",
        ProviderKind::DeepSeek => "deepseek",
        ProviderKind::OpenAi => "openai",
        ProviderKind::Codex => "codex",
        ProviderKind::Minimax => "minimax",
        ProviderKind::Kimi => "kimi",
        ProviderKind::OpencodeGo => "opencode_go",
        ProviderKind::Muse => "muse",
    }
}

fn str_to_kind(s: &str) -> Result<ProviderKind, ProxyError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "openai" | "open_ai" => Ok(ProviderKind::OpenAi),
        "anthropic" => Ok(ProviderKind::Anthropic),
        "zai" => Ok(ProviderKind::Zai),
        "deepseek" => Ok(ProviderKind::DeepSeek),
        "codex" => Ok(ProviderKind::Codex),
        "minimax" => Ok(ProviderKind::Minimax),
        "kimi" | "moonshot" => Ok(ProviderKind::Kimi),
        "opencode_go" | "opencode-go" => Ok(ProviderKind::OpencodeGo),
        "muse" => Ok(ProviderKind::Muse),
        other => Err(ProxyError::BadRequest(format!(
            "unknown provider kind: {other}"
        ))),
    }
}

fn auth_to_payload(a: &AuthConfig) -> AuthPayload {
    match a {
        AuthConfig::Passthrough => AuthPayload::Passthrough,
        AuthConfig::ApiKey { value } => AuthPayload::ApiKey {
            value: value.clone(),
        },
        AuthConfig::Bearer { value } => AuthPayload::Bearer {
            value: value.clone(),
        },
        AuthConfig::AnthropicOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthPayload::AnthropicOAuth {
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            expires_at_ms: *expires_at_ms,
        },
        AuthConfig::OpenAiOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthPayload::OpenAiOAuth {
            access_token: access_token.clone(),
            refresh_token: refresh_token.clone(),
            expires_at_ms: *expires_at_ms,
        },
        AuthConfig::CodexAuto => AuthPayload::CodexAuto,
    }
}

fn payload_to_auth(a: AuthPayload) -> AuthConfig {
    match a {
        AuthPayload::Passthrough => AuthConfig::Passthrough,
        AuthPayload::ApiKey { value } => AuthConfig::ApiKey { value },
        AuthPayload::Bearer { value } => AuthConfig::Bearer { value },
        AuthPayload::AnthropicOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthConfig::AnthropicOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        },
        AuthPayload::OpenAiOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        } => AuthConfig::OpenAiOAuth {
            access_token,
            refresh_token,
            expires_at_ms,
        },
        AuthPayload::CodexAuto => AuthConfig::CodexAuto,
    }
}

// ---------------------------------------------------------------------------
// GetAccountUsage
// ---------------------------------------------------------------------------

use crate::application::ports::AccountUsageRegistry;
use crate::domain::account_usage::{AccountUsageStatus, ProviderAccountUsage};
use proxy_admin_api::{
    AccountUsageResponse, ModelUsageDto, ProviderAccountUsageDto, ProviderUsageStatus,
    UsageSubItemDto, UsageWindowDto,
};

pub struct GetAccountUsage {
    registry: Arc<dyn AccountUsageRegistry>,
    read: Arc<dyn RequestLogReadPort>,
}

impl GetAccountUsage {
    pub fn new(registry: Arc<dyn AccountUsageRegistry>, read: Arc<dyn RequestLogReadPort>) -> Self {
        Self { registry, read }
    }

    pub fn execute(&self) -> AccountUsageResponse {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let from_ms = now_ms - 24 * 3600 * 1000;

        // Pull the live adapter map — picks up providers added at runtime.
        let adapters = self.registry.adapters();
        let mut providers: Vec<ProviderAccountUsageDto> = adapters
            .iter()
            .map(|(name, adapter)| {
                let mut dto = match adapter.fetch_usage() {
                    None => ProviderAccountUsageDto {
                        provider: name.clone(),
                        status: ProviderUsageStatus::NotSupported,
                        plan: None,
                        windows: vec![],
                        model_usage: None,
                        error_message: None,
                        monthly_cost_usd: None,
                    },
                    Some(Ok(usage)) => account_usage_to_dto(usage),
                    Some(Err(e)) => {
                        tracing::warn!(error = %e, "account usage fetch failed");
                        ProviderAccountUsageDto {
                            provider: name.clone(),
                            status: ProviderUsageStatus::Error,
                            plan: None,
                            windows: vec![],
                            model_usage: None,
                            error_message: Some(e.to_string()),
                            monthly_cost_usd: None,
                        }
                    }
                };

                // Enrich with per-model breakdown from proxy request log.
                match self.read.model_breakdown(name, from_ms, now_ms) {
                    Ok(rows) if !rows.is_empty() => {
                        let breakdown: Vec<ModelBreakdownItemDto> = rows
                            .into_iter()
                            .map(|r| ModelBreakdownItemDto {
                                model: r.model,
                                tokens: r.tokens,
                                calls: r.calls,
                                cost_usd: r.cost_usd,
                            })
                            .collect();
                        match &mut dto.model_usage {
                            Some(mu) => {
                                mu.model_breakdown = breakdown;
                            }
                            None => {
                                let total_tokens = breakdown.iter().map(|b| b.tokens).sum();
                                let total_calls = breakdown.iter().map(|b| b.calls).sum();
                                dto.model_usage = Some(ModelUsageDto {
                                    total_tokens,
                                    total_calls,
                                    period_start_ms: from_ms,
                                    period_end_ms: now_ms,
                                    model_breakdown: breakdown,
                                });
                            }
                        }
                    }
                    Ok(_) => {} // empty — no breakdown to add
                    Err(e) => {
                        tracing::debug!(error = %e, provider = %name, "model_breakdown query failed (non-fatal)");
                    }
                }

                // Monthly cost (last 30 days).
                match self.read.monthly_cost(name) {
                    Ok(cost) => { dto.monthly_cost_usd = Some(cost); }
                    Err(e) => { tracing::debug!(error = %e, provider = %name, "monthly_cost query failed (non-fatal)"); }
                }

                dto
            })
            .collect();

        providers.sort_by(|a, b| a.provider.cmp(&b.provider));
        AccountUsageResponse { providers }
    }
}

fn account_usage_to_dto(u: ProviderAccountUsage) -> ProviderAccountUsageDto {
    ProviderAccountUsageDto {
        provider: u.provider,
        status: match &u.status {
            AccountUsageStatus::Available => ProviderUsageStatus::Available,
            AccountUsageStatus::NotSupported => ProviderUsageStatus::NotSupported,
            AccountUsageStatus::Error(_) => ProviderUsageStatus::Error,
        },
        plan: u.plan,
        error_message: match &u.status {
            AccountUsageStatus::Error(msg) => Some(msg.clone()),
            _ => None,
        },
        monthly_cost_usd: None,
        windows: u
            .windows
            .into_iter()
            .map(|w| UsageWindowDto {
                label: w.label,
                used_pct: w.used_pct,
                used: w.used,
                limit: w.limit,
                resets_at_ms: w.resets_at_ms,
                sub_items: w
                    .sub_items
                    .into_iter()
                    .map(|s| UsageSubItemDto {
                        label: s.label,
                        used: s.used,
                    })
                    .collect(),
                is_balance_info: w.is_balance_info,
            })
            .collect(),
        model_usage: u.model_usage.map(|m| ModelUsageDto {
            total_tokens: m.total_tokens,
            total_calls: m.total_calls,
            period_start_ms: m.period_start_ms,
            period_end_ms: m.period_end_ms,
            model_breakdown: m
                .model_breakdown
                .into_iter()
                .map(|item| ModelBreakdownItemDto {
                    model: item.model,
                    tokens: item.tokens,
                    calls: item.calls,
                    cost_usd: item.cost_usd,
                })
                .collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ports::{AccountUsagePort, ModelBreakdownRow};
    use crate::domain::account_usage::{AccountUsageStatus, UsageWindow};
    use crate::domain::{DailyTotal, ModelTotal, RequestRow, UsageSummary};
    use std::collections::{BTreeMap, HashMap};
    use std::path::PathBuf;

    fn empty_stub_read() -> Arc<StubRead> {
        Arc::new(StubRead {
            total: 0,
            by_provider: BTreeMap::new(),
            by_status: BTreeMap::new(),
            rows: vec![],
        })
    }

    struct StubRead {
        total: u64,
        by_provider: BTreeMap<String, u64>,
        by_status: BTreeMap<String, u64>,
        rows: Vec<RequestRow>,
    }
    impl RequestLogReadPort for StubRead {
        fn total_count(&self) -> Result<u64, ProxyError> {
            Ok(self.total)
        }
        fn count_by_provider(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
            Ok(self.by_provider.clone())
        }
        fn count_by_status(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
            Ok(self.by_status.clone())
        }
        fn recent(&self, _: u32, _: u32) -> Result<Vec<RequestRow>, ProxyError> {
            Ok(self.rows.clone())
        }
        fn summarize(&self, from_ms: i64, to_ms: i64) -> Result<UsageSummary, ProxyError> {
            Ok(UsageSummary {
                from_ms,
                to_ms,
                daily: vec![DailyTotal {
                    date: "2026-05-03".into(),
                    requests: 3,
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_read_tokens: 10,
                    cache_creation_tokens: 5,
                    cost_usd: 0.25,
                }],
                models: vec![ModelTotal {
                    model: "claude-opus-4-5".into(),
                    provider: "anthropic".into(),
                    requests: 3,
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_read_tokens: 10,
                    cache_creation_tokens: 5,
                    cost_usd: 0.25,
                }],
            })
        }
        fn quota_seed(
            &self,
            _cutoff_ms: i64,
        ) -> Result<Vec<crate::application::ports::QuotaSeedRow>, ProxyError> {
            Ok(vec![])
        }
        fn count_translations(
            &self,
        ) -> Result<crate::application::ports::TranslationCounts, ProxyError> {
            Ok(crate::application::ports::TranslationCounts::default())
        }
        fn model_breakdown(
            &self,
            _provider: &str,
            _from_ms: i64,
            _to_ms: i64,
        ) -> Result<Vec<ModelBreakdownRow>, ProxyError> {
            Ok(vec![])
        }
        fn monthly_cost(&self, _provider: &str) -> Result<f64, ProxyError> {
            Ok(0.0)
        }
    }

    fn stub() -> Arc<dyn RequestLogReadPort> {
        Arc::new(StubRead {
            total: 7,
            by_provider: BTreeMap::from([("anthropic".into(), 4), ("zai".into(), 3)]),
            by_status: BTreeMap::from([("completed".into(), 6), ("errored".into(), 1)]),
            rows: vec![],
        })
    }

    #[test]
    fn get_status_aggregates_counts() {
        let cfg = Arc::new(RwLock::new(Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![],
            routing: vec![],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        }));
        let uc = GetStatus::new(stub(), 1_000, cfg, false);
        let s = uc.execute().unwrap();
        assert_eq!(s.total_requests, 7);
        assert_eq!(s.requests_by_provider.get("anthropic"), Some(&4));
        assert_eq!(s.requests_by_status.get("completed"), Some(&6));
        assert_eq!(s.started_at_ms, 1_000);
        assert!(s.affinity.enabled); // default is enabled
    }

    #[test]
    fn status_reports_container_flag() {
        let cfg = Arc::new(RwLock::new(Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![],
            routing: vec![],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        }));
        let uc = GetStatus::new(stub(), 1_000, cfg, true);
        let s = uc.execute().unwrap();
        assert!(s.managed_by_container);
    }

    #[test]
    fn get_recent_clamps_limit_to_max() {
        let uc = GetRecentRequests::new(stub());
        // No way to observe the clamp via the stub's fixed return, but we
        // can at least confirm it doesn't panic on extreme values.
        let _ = uc.execute(Some(0), None).unwrap();
        let _ = uc.execute(Some(u32::MAX), None).unwrap();
    }

    #[test]
    fn config_to_payload_roundtrip() {
        let cfg = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "anthropic".into(),
                kind: ProviderKind::Anthropic,
                auth: AuthConfig::ApiKey {
                    value: "sk-test".into(),
                },
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            routing: vec![RoutingRule {
                match_spec: MatchSpec {
                    model: Some("*".into()),
                },
                provider: "anthropic".into(),
                fallback: vec![],
                strategy: Default::default(),
                priority: None,
            }],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        };
        let payload = config_to_payload(&cfg);
        assert_eq!(payload.port, 8787);
        assert_eq!(payload.providers.len(), 1);
        assert!(matches!(
            payload.providers[0].auth,
            AuthPayload::ApiKey { .. }
        ));
        assert_eq!(payload.routing[0].provider, "anthropic");
    }

    fn config_with_thinking(
        kind: ProviderKind,
        level: crate::config::ThinkingLevel,
        force: bool,
    ) -> Config {
        Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                name: "p".into(),
                kind,
                auth: AuthConfig::Bearer { value: "k".into() },
                anthropic_base_url: None,
                openai_base_url: Some("https://example.invalid".into()),
                format_mode: crate::config::FormatMode::Both,
                thinking_level: level,
                thinking_force: force,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        }
    }

    #[test]
    fn payload_round_trips_the_thinking_level() {
        let cfg =
            config_with_thinking(ProviderKind::Kimi, crate::config::ThinkingLevel::High, true);
        let payload = config_to_payload(&cfg);
        assert_eq!(payload.providers[0].thinking_level.as_deref(), Some("high"));
        assert_eq!(payload.providers[0].thinking_force, Some(true));

        let restored = payload_to_config(
            payload,
            PathBuf::from("/tmp/p.db"),
            PathBuf::from("/tmp/pr.db"),
            &cfg,
        )
        .unwrap();
        assert_eq!(
            restored.providers[0].thinking_level,
            crate::config::ThinkingLevel::High
        );
        assert!(restored.providers[0].thinking_force);
    }

    #[test]
    fn config_payload_carries_model_formats_both_ways() {
        let mut cfg = config_with_thinking(
            ProviderKind::Zai,
            crate::config::ThinkingLevel::Unset,
            false,
        );
        cfg.providers[0].model_formats = Some("glm-*=openai".into());

        let payload = config_to_payload(&cfg);
        assert_eq!(
            payload.providers[0].model_formats.as_deref(),
            Some("glm-*=openai")
        );

        let restored = payload_to_config(
            payload,
            PathBuf::from("/tmp/p.db"),
            PathBuf::from("/tmp/pr.db"),
            &cfg,
        )
        .unwrap();
        assert_eq!(
            restored.providers[0].model_formats.as_deref(),
            Some("glm-*=openai")
        );
    }

    #[test]
    fn payload_to_config_forces_thinking_force_false_when_level_is_unset() {
        // A stale `thinking_force: true` saved alongside `Unset` (e.g. from
        // before the level was cleared) must not survive a round trip: the
        // TUI hides the Force row for `Unset`, so a leftover `true` would be
        // invisible and would silently reactivate once a level was set.
        let cfg = config_with_thinking(
            ProviderKind::Kimi,
            crate::config::ThinkingLevel::Unset,
            true,
        );
        let payload = config_to_payload(&cfg);
        assert_eq!(payload.providers[0].thinking_force, Some(true));

        let restored = payload_to_config(
            payload,
            PathBuf::from("/tmp/p.db"),
            PathBuf::from("/tmp/pr.db"),
            &cfg,
        )
        .unwrap();
        assert_eq!(
            restored.providers[0].thinking_level,
            crate::config::ThinkingLevel::Unset
        );
        assert!(!restored.providers[0].thinking_force);
    }

    #[test]
    fn payload_to_config_rejects_a_level_the_kind_does_not_offer() {
        // DeepSeek maps low/medium to high server-side, so they are not offered.
        let mut payload = config_to_payload(&config_with_thinking(
            ProviderKind::DeepSeek,
            crate::config::ThinkingLevel::Max,
            false,
        ));
        payload.providers[0].thinking_level = Some("low".into());
        let err = payload_to_config(
            payload,
            PathBuf::from("/tmp/p.db"),
            PathBuf::from("/tmp/pr.db"),
            &config_with_thinking(
                ProviderKind::DeepSeek,
                crate::config::ThinkingLevel::Unset,
                false,
            ),
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("thinking_level"), "got: {msg}");
        assert!(
            msg.contains("high"),
            "the error must list the valid levels: {msg}"
        );
    }

    #[test]
    fn payload_to_config_treats_missing_and_empty_level_as_unset() {
        for value in [None, Some(String::new())] {
            let mut payload = config_to_payload(&config_with_thinking(
                ProviderKind::Zai,
                crate::config::ThinkingLevel::High,
                false,
            ));
            payload.providers[0].thinking_level = value;
            let restored = payload_to_config(
                payload,
                PathBuf::from("/tmp/p.db"),
                PathBuf::from("/tmp/pr.db"),
                &config_with_thinking(
                    ProviderKind::Zai,
                    crate::config::ThinkingLevel::Unset,
                    false,
                ),
            )
            .unwrap();
            assert_eq!(
                restored.providers[0].thinking_level,
                crate::config::ThinkingLevel::Unset
            );
        }
    }

    #[test]
    fn config_payload_preserves_thinking_mode() {
        let cfg = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "minimax".into(),
                kind: ProviderKind::Minimax,
                auth: AuthConfig::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::StripAll,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            routing: vec![],
            affinity: AffinityConfig::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        };

        let payload = config_to_payload(&cfg);
        assert_eq!(
            payload.providers[0].thinking_mode.as_deref(),
            Some("strip_all")
        );

        let restored = payload_to_config(
            payload,
            PathBuf::from("/tmp/proxy.db"),
            PathBuf::from("/tmp/pricing.db"),
            &cfg,
        )
        .unwrap();
        assert_eq!(
            restored.providers[0].thinking_mode,
            crate::config::ThinkingMode::StripAll
        );
    }

    #[test]
    fn config_payload_preserves_sanitize_empty_tools() {
        let cfg = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "moonshot".into(),
                kind: ProviderKind::Kimi,
                auth: AuthConfig::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: true,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }],
            routing: vec![],
            affinity: AffinityConfig::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        };

        let payload = config_to_payload(&cfg);
        assert_eq!(payload.providers[0].sanitize_empty_tools, Some(true));

        let restored = payload_to_config(
            payload,
            PathBuf::from("/tmp/proxy.db"),
            PathBuf::from("/tmp/pricing.db"),
            &cfg,
        )
        .unwrap();
        assert!(restored.providers[0].sanitize_empty_tools);
    }

    #[test]
    fn payload_to_config_rejects_invalid_thinking_mode() {
        let p = ConfigPayload {
            port: 8787,
            providers: vec![ProviderPayload {
                name: "minimax".into(),
                kind: "minimax".into(),
                mode: None,
                enabled: true,
                auth: AuthPayload::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: Some("garbage".into()),
                thinking_level: None,
                thinking_force: None,
                format_mode: None,
                max_concurrent: None,
                sanitize_empty_tools: None,
                model_formats: None,
            }],
            routing: vec![],
            quota: vec![],
            affinity: AffinityPayload::default(),
            proxy_db: None,
            pricing_db: None,
            models: None,
            router: None,
        };
        let existing = Config {
            port: 8787,
            proxy_db: PathBuf::new(),
            pricing_db: PathBuf::new(),
            providers: vec![],
            routing: vec![],
            affinity: AffinityConfig::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        };

        let err = payload_to_config(p, PathBuf::new(), PathBuf::new(), &existing).unwrap_err();
        assert!(err.to_string().contains("invalid thinking_mode"));
    }

    #[test]
    fn get_usage_summary_maps_domain_to_dto() {
        let uc = GetUsageSummary::new(stub());
        let resp = uc.execute(0, i64::MAX).unwrap();
        assert_eq!(resp.from_ms, 0);
        assert_eq!(resp.to_ms, i64::MAX);
        assert_eq!(resp.daily.len(), 1);
        assert_eq!(resp.daily[0].requests, 3);
        assert_eq!(resp.models.len(), 1);
        assert_eq!(resp.models[0].model, "claude-opus-4-5");
    }

    #[test]
    fn get_usage_summary_rejects_inverted_range() {
        let uc = GetUsageSummary::new(stub());
        let err = uc.execute(100, 50).unwrap_err();
        assert!(matches!(err, ProxyError::BadRequest(_)));
    }

    #[test]
    fn payload_to_config_rejects_unknown_kind() {
        let p = ConfigPayload {
            port: 8787,
            providers: vec![ProviderPayload {
                name: "x".into(),
                kind: "bogus".into(),
                mode: None,
                enabled: true,
                auth: AuthPayload::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: None,
                thinking_level: None,
                thinking_force: None,
                format_mode: None,
                max_concurrent: None,
                sanitize_empty_tools: None,
                model_formats: None,
            }],
            routing: vec![],
            quota: vec![],
            affinity: AffinityPayload {
                enabled: true,
                headers: vec![],
            },
            proxy_db: None,
            pricing_db: None,
            models: None,
            router: None,
        };
        let existing = Config {
            port: 8787,
            proxy_db: PathBuf::new(),
            pricing_db: PathBuf::new(),
            providers: vec![],
            routing: vec![],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        };
        let err = payload_to_config(p, PathBuf::new(), PathBuf::new(), &existing).unwrap_err();
        assert!(format!("{err}").contains("bogus"));
    }

    #[test]
    fn payload_to_config_preserves_quota_rules() {
        use crate::config::QuotaRule;

        let original = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![QuotaRule {
                provider: "zai".into(),
                window: "rolling:1h".into(),
                max_requests: Some(100),
                max_input_tokens: None,
                max_output_tokens: None,
                warn_pct: 80,
            }],
            models: vec![],
            router: Default::default(),
        };
        let payload = config_to_payload(&original);
        let roundtripped = payload_to_config(
            payload,
            original.proxy_db.clone(),
            original.pricing_db.clone(),
            &original,
        )
        .unwrap();
        assert_eq!(
            roundtripped.quota.len(),
            1,
            "quota rules must survive a config PUT round-trip"
        );
        assert_eq!(roundtripped.quota[0].provider, "zai");
    }

    #[test]
    fn payload_to_config_parses_enabled() {
        let original = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "off".into(),
                kind: ProviderKind::Anthropic,
                auth: AuthConfig::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Disabled,
                model_formats: None,
            }],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        };
        let payload = config_to_payload(&original);
        // A disabled provider with no routing references is a valid config.
        let roundtripped = payload_to_config(
            payload,
            original.proxy_db.clone(),
            original.pricing_db.clone(),
            &original,
        )
        .unwrap();
        assert!(
            roundtripped.providers[0].mode == ProviderMode::Disabled,
            "enabled=false must survive a config PUT round-trip"
        );
    }

    #[test]
    fn config_to_payload_round_trips_enabled() {
        let cfg = Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "off".into(),
                kind: ProviderKind::Anthropic,
                auth: AuthConfig::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Disabled,
                model_formats: None,
            }],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        };
        let payload = config_to_payload(&cfg);
        assert!(!payload.providers[0].enabled);
    }

    fn cfg_with_mode(mode: ProviderMode) -> Config {
        Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            providers: vec![ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: "parked".into(),
                kind: ProviderKind::Anthropic,
                auth: AuthConfig::Passthrough,
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode,
                model_formats: None,
            }],
            routing: vec![],
            affinity: Default::default(),
            quota: vec![],
            models: vec![],
            router: Default::default(),
        }
    }

    #[test]
    fn monitor_mode_survives_a_config_put_round_trip() {
        let original = cfg_with_mode(ProviderMode::Monitor);
        let payload = config_to_payload(&original);
        let roundtripped = payload_to_config(
            payload,
            original.proxy_db.clone(),
            original.pricing_db.clone(),
            &original,
        )
        .unwrap();
        assert_eq!(roundtripped.providers[0].mode, ProviderMode::Monitor);
    }

    #[test]
    fn config_to_payload_reports_a_parked_provider_as_not_enabled() {
        let payload = config_to_payload(&cfg_with_mode(ProviderMode::Monitor));
        assert_eq!(payload.providers[0].mode.as_deref(), Some("monitor"));
        assert!(
            !payload.providers[0].enabled,
            "a client that only knows the legacy flag must not think a parked \
             provider is serving traffic"
        );
    }

    #[test]
    fn a_payload_without_mode_still_honours_the_legacy_enabled_flag() {
        let original = cfg_with_mode(ProviderMode::Enabled);
        let mut payload = config_to_payload(&original);
        // What a client predating `mode` sends when it turns a provider off.
        payload.providers[0].mode = None;
        payload.providers[0].enabled = false;

        let roundtripped = payload_to_config(
            payload,
            original.proxy_db.clone(),
            original.pricing_db.clone(),
            &original,
        )
        .unwrap();

        assert_eq!(roundtripped.providers[0].mode, ProviderMode::Disabled);
    }

    #[test]
    fn an_unknown_mode_is_rejected_instead_of_defaulting() {
        let original = cfg_with_mode(ProviderMode::Enabled);
        let mut payload = config_to_payload(&original);
        payload.providers[0].mode = Some("paused".into());

        let err = payload_to_config(
            payload,
            original.proxy_db.clone(),
            original.pricing_db.clone(),
            &original,
        )
        .unwrap_err();

        assert!(
            format!("{err:?}").contains("paused"),
            "the error should quote the bad value, got: {err:?}"
        );
    }

    // --- GetAccountUsage tests ---

    struct StubAccountUsage {
        result: Option<Result<ProviderAccountUsage, String>>,
    }

    impl AccountUsagePort for StubAccountUsage {
        fn fetch_usage(&self) -> Option<Result<ProviderAccountUsage, ProxyError>> {
            self.result.as_ref().map(|r| match r {
                Ok(usage) => Ok(usage.clone()),
                Err(msg) => Err(ProxyError::UpstreamUsage {
                    provider: "stub".to_string(),
                    message: msg.clone(),
                }),
            })
        }
    }

    #[test]
    fn get_account_usage_returns_not_supported_for_none() {
        let mut map = HashMap::new();
        map.insert(
            "anthropic".to_string(),
            Arc::new(StubAccountUsage { result: None }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute();
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::NotSupported);
    }

    #[test]
    fn get_account_usage_returns_available_on_success() {
        let usage = ProviderAccountUsage {
            provider: "zai".to_string(),
            status: AccountUsageStatus::Available,
            plan: Some("pro".to_string()),
            windows: vec![UsageWindow {
                label: "5h Token".to_string(),
                used_pct: 40.0,
                used: Some(16_000_000),
                limit: Some(40_000_000),
                resets_at_ms: Some(1_746_300_000_000),
                sub_items: vec![],
                is_balance_info: false,
            }],
            model_usage: None,
        };
        let mut map = HashMap::new();
        map.insert(
            "zai".to_string(),
            Arc::new(StubAccountUsage {
                result: Some(Ok(usage)),
            }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute();
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::Available);
        assert_eq!(resp.providers[0].plan.as_deref(), Some("pro"));
        assert_eq!(resp.providers[0].windows.len(), 1);
    }

    #[test]
    fn get_account_usage_returns_error_on_failure() {
        let mut map = HashMap::new();
        map.insert(
            "bad".to_string(),
            Arc::new(StubAccountUsage {
                result: Some(Err("timeout".to_string())),
            }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute();
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::Error);
    }

    #[test]
    fn get_account_usage_sorts_providers_by_name() {
        let mut map = HashMap::new();
        map.insert(
            "zai".to_string(),
            Arc::new(StubAccountUsage { result: None }) as Arc<dyn AccountUsagePort>,
        );
        map.insert(
            "anthropic".to_string(),
            Arc::new(StubAccountUsage { result: None }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute();
        assert_eq!(resp.providers[0].provider, "anthropic");
        assert_eq!(resp.providers[1].provider, "zai");
    }

    #[test]
    fn get_account_usage_empty_map_returns_empty() {
        let uc = GetAccountUsage::new(Arc::new(HashMap::new()), empty_stub_read());
        let resp = uc.execute();
        assert!(resp.providers.is_empty());
    }

    mod patch_config {
        use super::*;
        use crate::config::RoutingStrategy;
        use proxy_admin_api::{RouterSettingsPayload, RoutingStrategyPayload};

        struct CountingRepo {
            saves: std::sync::Mutex<Vec<Config>>,
        }

        impl CountingRepo {
            fn new() -> Arc<Self> {
                Arc::new(Self {
                    saves: std::sync::Mutex::new(Vec::new()),
                })
            }

            fn save_count(&self) -> usize {
                self.saves.lock().unwrap().len()
            }
        }

        impl ConfigRepository for CountingRepo {
            fn load(&self) -> Result<Config, crate::config::ConfigError> {
                Err(crate::config::ConfigError::Validation("unused".into()))
            }

            fn save(&self, config: &Config) -> Result<(), crate::config::ConfigError> {
                self.saves.lock().unwrap().push(config.clone());
                Ok(())
            }
        }

        fn patch_provider(name: &str, auth: AuthConfig) -> ProviderConfig {
            ProviderConfig {
                thinking_level: crate::config::ThinkingLevel::Unset,
                thinking_force: false,
                name: name.into(),
                kind: ProviderKind::Anthropic,
                auth,
                anthropic_base_url: Some("https://example.invalid".into()),
                openai_base_url: None,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                format_mode: crate::config::FormatMode::Both,
                max_concurrent: None,
                sanitize_empty_tools: false,
                mode: ProviderMode::Enabled,
                model_formats: None,
            }
        }

        fn patch_fixture() -> (Arc<RwLock<Config>>, Arc<CountingRepo>, PatchConfig) {
            let cfg = Config {
                port: 8787,
                proxy_db: PathBuf::from("/tmp/proxy.db"),
                pricing_db: PathBuf::from("/tmp/pricing.db"),
                providers: vec![
                    patch_provider(
                        "a",
                        AuthConfig::AnthropicOAuth {
                            access_token: "A".into(),
                            refresh_token: "R".into(),
                            expires_at_ms: 1,
                        },
                    ),
                    patch_provider("b", AuthConfig::ApiKey { value: "kb".into() }),
                ],
                routing: vec![RoutingRule {
                    match_spec: MatchSpec {
                        model: Some("*".into()),
                    },
                    provider: "a".into(),
                    fallback: vec![],
                    strategy: Default::default(),
                    priority: None,
                }],
                affinity: Default::default(),
                quota: vec![],
                models: vec![],
                router: Default::default(),
            };
            let http = reqwest::Client::new();
            let quota: Arc<dyn QuotaPort> = Arc::new(crate::adapters::quota::NoopQuota);
            let initial = crate::adapters::providers::builder::build_from_config(
                &cfg,
                http.clone(),
                quota.clone(),
            )
            .unwrap();
            let live = Arc::new(crate::adapters::providers::LiveProvider::new(
                initial, quota,
            ));
            let config = Arc::new(RwLock::new(cfg));
            let repo = CountingRepo::new();
            let uc = PatchConfig::new(config.clone(), repo.clone(), live, http);
            (config, repo, uc)
        }

        fn snapshot(config: &Arc<RwLock<Config>>) -> ConfigPayload {
            config_to_payload(&config.read().unwrap())
        }

        fn bad_request(err: ProxyError) -> String {
            match err {
                ProxyError::BadRequest(m) => m,
                other => panic!("expected BadRequest, got {other:?}"),
            }
        }

        #[test]
        fn update_provider_keeps_tokens_refreshed_after_client_read() {
            let (config, repo, uc) = patch_fixture();
            let stale = snapshot(&config);
            {
                let mut cfg = config.write().unwrap();
                cfg.providers[0].auth = AuthConfig::AnthropicOAuth {
                    access_token: "B".into(),
                    refresh_token: "R2".into(),
                    expires_at_ms: 2,
                };
            }
            let mut provider = stale.providers[0].clone();
            provider.thinking_level = Some("high".into());

            uc.execute(ConfigPatch::UpdateProvider {
                name: "a".into(),
                req: ProviderUpdateRequest {
                    provider,
                    keep_stored_auth: true,
                },
            })
            .unwrap();

            let cfg = config.read().unwrap();
            match &cfg.providers[0].auth {
                AuthConfig::AnthropicOAuth { access_token, .. } => assert_eq!(access_token, "B"),
                other => panic!("unexpected auth {other:?}"),
            }
            assert_eq!(
                cfg.providers[0].thinking_level,
                crate::config::ThinkingLevel::High
            );
            assert_eq!(repo.save_count(), 1);
        }

        #[test]
        fn update_provider_replaces_auth_when_not_keeping() {
            let (config, _repo, uc) = patch_fixture();
            let mut provider = snapshot(&config).providers[0].clone();
            provider.auth = AuthPayload::ApiKey {
                value: "new".into(),
            };

            uc.execute(ConfigPatch::UpdateProvider {
                name: "a".into(),
                req: ProviderUpdateRequest {
                    provider,
                    keep_stored_auth: false,
                },
            })
            .unwrap();

            match &config.read().unwrap().providers[0].auth {
                AuthConfig::ApiKey { value } => assert_eq!(value, "new"),
                other => panic!("unexpected auth {other:?}"),
            }
        }

        #[test]
        fn create_provider_rejects_duplicate_name() {
            let (config, repo, uc) = patch_fixture();
            let dup = snapshot(&config).providers[1].clone();
            let err = uc.execute(ConfigPatch::CreateProvider(dup)).unwrap_err();
            assert!(bad_request(err).contains("already exists"));
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn create_provider_appends() {
            let (config, repo, uc) = patch_fixture();
            let mut fresh = snapshot(&config).providers[1].clone();
            fresh.name = "c".into();
            let out = uc.execute(ConfigPatch::CreateProvider(fresh)).unwrap();
            assert_eq!(out.providers.len(), 3);
            assert_eq!(config.read().unwrap().providers[2].name, "c");
            assert_eq!(repo.save_count(), 1);
        }

        #[test]
        fn update_provider_rejects_rename() {
            let (config, _repo, uc) = patch_fixture();
            let mut provider = snapshot(&config).providers[0].clone();
            provider.name = "b".into();
            let err = uc
                .execute(ConfigPatch::UpdateProvider {
                    name: "a".into(),
                    req: ProviderUpdateRequest {
                        provider,
                        keep_stored_auth: true,
                    },
                })
                .unwrap_err();
            assert!(bad_request(err).contains("rename"));
        }

        #[test]
        fn update_unknown_provider_is_rejected() {
            let (config, _repo, uc) = patch_fixture();
            let mut provider = snapshot(&config).providers[0].clone();
            provider.name = "zzz".into();
            let err = uc
                .execute(ConfigPatch::UpdateProvider {
                    name: "zzz".into(),
                    req: ProviderUpdateRequest {
                        provider,
                        keep_stored_auth: false,
                    },
                })
                .unwrap_err();
            assert!(bad_request(err).contains("not found"));
        }

        #[test]
        fn delete_referenced_provider_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            let err = uc
                .execute(ConfigPatch::DeleteProvider("a".into()))
                .unwrap_err();
            let msg = bad_request(err);
            assert!(msg.contains("referenced by routing rule"), "{msg}");
            let cfg = config.read().unwrap();
            assert_eq!(cfg.providers.len(), 2);
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn delete_provider_referenced_as_fallback_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            {
                let mut cfg = config.write().unwrap();
                cfg.routing[0].fallback = vec!["b".into()];
            }
            let err = uc
                .execute(ConfigPatch::DeleteProvider("b".into()))
                .unwrap_err();
            let msg = bad_request(err);
            assert!(msg.contains("referenced by routing rule"), "{msg}");
            assert_eq!(config.read().unwrap().providers.len(), 2);
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn delete_provider_referenced_by_quota_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            {
                let mut cfg = config.write().unwrap();
                cfg.quota = vec![crate::config::QuotaRule {
                    provider: "b".into(),
                    window: "daily".into(),
                    max_requests: Some(10),
                    max_input_tokens: None,
                    max_output_tokens: None,
                    warn_pct: 80,
                }];
            }
            let err = uc
                .execute(ConfigPatch::DeleteProvider("b".into()))
                .unwrap_err();
            let msg = bad_request(err);
            assert_eq!(msg, "provider 'b' is referenced by quota rule 0");
            assert_eq!(config.read().unwrap().providers.len(), 2);
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn update_provider_with_empty_same_type_secret_keeps_stored_auth() {
            let (config, _repo, uc) = patch_fixture();
            let snap = snapshot(&config);
            let mut oauth = snap.providers[0].clone();
            oauth.auth = AuthPayload::AnthropicOAuth {
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at_ms: 0,
            };
            let mut api_key = snap.providers[1].clone();
            api_key.auth = AuthPayload::ApiKey {
                value: String::new(),
            };
            for (name, provider) in [("a", oauth), ("b", api_key)] {
                uc.execute(ConfigPatch::UpdateProvider {
                    name: name.into(),
                    req: ProviderUpdateRequest {
                        provider,
                        keep_stored_auth: true,
                    },
                })
                .unwrap();
            }
            let cfg = config.read().unwrap();
            assert!(matches!(
                &cfg.providers[0].auth,
                AuthConfig::AnthropicOAuth { access_token, refresh_token, expires_at_ms: 1 }
                    if access_token == "A" && refresh_token == "R"
            ));
            assert!(matches!(
                &cfg.providers[1].auth,
                AuthConfig::ApiKey { value } if value == "kb"
            ));
        }

        #[test]
        fn update_provider_with_new_auth_type_replaces_even_when_keeping() {
            let (config, _repo, uc) = patch_fixture();
            let mut provider = snapshot(&config).providers[0].clone();
            provider.auth = AuthPayload::ApiKey {
                value: "switched".into(),
            };
            uc.execute(ConfigPatch::UpdateProvider {
                name: "a".into(),
                req: ProviderUpdateRequest {
                    provider,
                    keep_stored_auth: true,
                },
            })
            .unwrap();
            match &config.read().unwrap().providers[0].auth {
                AuthConfig::ApiKey { value } => assert_eq!(value, "switched"),
                other => panic!("unexpected auth {other:?}"),
            }
        }

        #[test]
        fn settings_patch_overrides_db_paths() {
            let (config, _repo, uc) = patch_fixture();
            let out = uc
                .execute(ConfigPatch::Settings(SettingsPayload {
                    port: 8787,
                    proxy_db: Some("/tmp/other-proxy.db".into()),
                    pricing_db: Some("/tmp/other-pricing.db".into()),
                }))
                .unwrap();
            assert_eq!(out.proxy_db.as_deref(), Some("/tmp/other-proxy.db"));
            assert_eq!(out.pricing_db.as_deref(), Some("/tmp/other-pricing.db"));
            let cfg = config.read().unwrap();
            assert_eq!(cfg.proxy_db, PathBuf::from("/tmp/other-proxy.db"));
            assert_eq!(cfg.pricing_db, PathBuf::from("/tmp/other-pricing.db"));
        }

        #[test]
        fn delete_unreferenced_provider_succeeds() {
            let (config, repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::DeleteProvider("b".into())).unwrap();
            let cfg = config.read().unwrap();
            assert_eq!(cfg.providers.len(), 1);
            assert_eq!(cfg.providers[0].name, "a");
            assert_eq!(repo.save_count(), 1);
        }

        #[test]
        fn routing_patch_leaves_providers_untouched() {
            let (config, _repo, uc) = patch_fixture();
            let before = snapshot(&config);
            let mut routing = before.routing.clone();
            routing[0].r#match.model = Some("claude-*".into());
            routing[0].fallback = vec!["b".into()];

            uc.execute(ConfigPatch::Routing(RoutingSectionPayload {
                routing,
                affinity: AffinityPayload {
                    enabled: false,
                    headers: vec!["x-session-id".into()],
                },
                router: None,
            }))
            .unwrap();

            let after = snapshot(&config);
            assert_eq!(after.providers, before.providers);
            assert_eq!(after.routing[0].r#match.model.as_deref(), Some("claude-*"));
            assert_eq!(after.routing[0].fallback, vec!["b".to_string()]);
            assert!(!after.affinity.enabled);
        }

        fn smart_alias(provider: &str) -> ModelAliasPayload {
            ModelAliasPayload {
                name: "smart".into(),
                strategy: RoutingStrategyPayload::RoundRobin,
                targets: vec![ModelTargetPayload {
                    provider: provider.into(),
                    model: "claude-sonnet-4".into(),
                }],
            }
        }

        #[test]
        fn models_patch_replaces_models() {
            let (config, repo, uc) = patch_fixture();
            let out = uc
                .execute(ConfigPatch::Models(ModelsSectionPayload {
                    models: vec![smart_alias("b")],
                }))
                .unwrap();
            assert_eq!(out.models, Some(vec![smart_alias("b")]));
            let cfg = config.read().unwrap();
            assert_eq!(cfg.models.len(), 1);
            assert_eq!(cfg.models[0].strategy, RoutingStrategy::RoundRobin);
            assert_eq!(cfg.models[0].targets[0].provider, "b");
            assert_eq!(repo.save_count(), 1);
        }

        #[test]
        fn models_patch_with_unknown_provider_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            let err = uc
                .execute(ConfigPatch::Models(ModelsSectionPayload {
                    models: vec![smart_alias("ghost")],
                }))
                .unwrap_err();
            assert!(bad_request(err).contains("unknown provider 'ghost'"));
            assert!(config.read().unwrap().models.is_empty());
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn delete_provider_referenced_by_alias_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Models(ModelsSectionPayload {
                models: vec![smart_alias("b")],
            }))
            .unwrap();
            let err = uc
                .execute(ConfigPatch::DeleteProvider("b".into()))
                .unwrap_err();
            let msg = bad_request(err);
            assert!(msg.contains("referenced by model 'smart'"), "{msg}");
            assert_eq!(config.read().unwrap().providers.len(), 2);
            assert_eq!(repo.save_count(), 1);
        }

        #[test]
        fn config_put_round_trips_models() {
            let (config, _repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Models(ModelsSectionPayload {
                models: vec![smart_alias("a")],
            }))
            .unwrap();
            let payload = snapshot(&config);
            let back = payload_to_config(
                payload.clone(),
                PathBuf::from("/tmp/p"),
                PathBuf::from("/tmp/q"),
                &config.read().unwrap(),
            )
            .unwrap();
            assert_eq!(back.models, config.read().unwrap().models);
        }

        #[test]
        fn routing_patch_sets_router_settings_and_keeps_them_when_absent() {
            let (config, _repo, uc) = patch_fixture();
            let before = snapshot(&config);
            uc.execute(ConfigPatch::Routing(RoutingSectionPayload {
                routing: before.routing.clone(),
                affinity: before.affinity.clone(),
                router: Some(RouterSettingsPayload {
                    num_retries: 2,
                    request_timeout_secs: Some(30),
                }),
            }))
            .unwrap();
            let after = snapshot(&config);
            assert_eq!(
                after.router,
                Some(RouterSettingsPayload {
                    num_retries: 2,
                    request_timeout_secs: Some(30),
                })
            );
            assert_eq!(config.read().unwrap().router.num_retries, 2);

            uc.execute(ConfigPatch::Routing(RoutingSectionPayload {
                routing: before.routing.clone(),
                affinity: before.affinity.clone(),
                router: None,
            }))
            .unwrap();
            assert_eq!(
                snapshot(&config).router.unwrap().num_retries,
                2,
                "absent keeps current"
            );
        }

        #[test]
        fn routing_patch_rejects_out_of_range_router_settings() {
            let (config, repo, uc) = patch_fixture();
            let before = snapshot(&config);
            let err = uc
                .execute(ConfigPatch::Routing(RoutingSectionPayload {
                    routing: before.routing,
                    affinity: before.affinity,
                    router: Some(RouterSettingsPayload {
                        num_retries: 9,
                        request_timeout_secs: None,
                    }),
                }))
                .unwrap_err();
            assert!(bad_request(err).contains("num_retries"));
            assert_eq!(repo.save_count(), 0);
        }

        #[test]
        fn full_config_put_without_models_or_router_keeps_them() {
            // An older client (e.g. a proxy-tui built before aliases existed)
            // PUTs a whole config without these fields; they must survive.
            let (config, _repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Models(ModelsSectionPayload {
                models: vec![smart_alias("a")],
            }))
            .unwrap();
            config.write().unwrap().router.num_retries = 2;
            let mut old_client: serde_json::Value =
                serde_json::to_value(snapshot(&config)).unwrap();
            old_client.as_object_mut().unwrap().remove("models");
            old_client.as_object_mut().unwrap().remove("router");
            let payload: ConfigPayload = serde_json::from_value(old_client).unwrap();

            let cfg = config.read().unwrap().clone();
            let back =
                payload_to_config(payload, cfg.proxy_db.clone(), cfg.pricing_db.clone(), &cfg)
                    .unwrap();
            assert_eq!(back.models, cfg.models);
            assert_eq!(back.router.num_retries, 2);
        }

        #[test]
        fn full_config_put_with_empty_models_clears_them() {
            let (config, _repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Models(ModelsSectionPayload {
                models: vec![smart_alias("a")],
            }))
            .unwrap();
            let mut payload = snapshot(&config);
            payload.models = Some(vec![]);
            let cfg = config.read().unwrap().clone();
            let back =
                payload_to_config(payload, cfg.proxy_db.clone(), cfg.pricing_db.clone(), &cfg)
                    .unwrap();
            assert!(back.models.is_empty());
        }

        #[test]
        fn quota_patch_replaces_quota_section() {
            let (config, _repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Quota(QuotaSectionPayload {
                quota: vec![QuotaPayload {
                    provider: "a".into(),
                    window: "5h".into(),
                    max_requests: Some(10),
                    max_input_tokens: None,
                    max_output_tokens: None,
                    warn_pct: 80,
                }],
            }))
            .unwrap();
            let cfg = config.read().unwrap();
            assert_eq!(cfg.quota.len(), 1);
            assert_eq!(cfg.quota[0].max_requests, Some(10));
        }

        #[test]
        fn settings_patch_updates_port_only() {
            let (config, _repo, uc) = patch_fixture();
            let before = snapshot(&config);
            let out = uc
                .execute(ConfigPatch::Settings(SettingsPayload {
                    port: 9999,
                    proxy_db: None,
                    pricing_db: None,
                }))
                .unwrap();
            assert_eq!(out.port, 9999);
            let after = snapshot(&config);
            assert_eq!(after.port, 9999);
            assert_eq!(after.providers, before.providers);
            assert_eq!(after.proxy_db, before.proxy_db);
            assert_eq!(after.pricing_db, before.pricing_db);
            assert_eq!(after.routing.len(), before.routing.len());
            assert_eq!(after.quota, before.quota);
            assert_eq!(after.affinity, before.affinity);
        }

        #[test]
        fn update_config_still_replaces_whole_config() {
            let (config, repo, _uc) = patch_fixture();
            let http = reqwest::Client::new();
            let quota: Arc<dyn QuotaPort> = Arc::new(crate::adapters::quota::NoopQuota);
            let initial = crate::adapters::providers::builder::build_from_config(
                &config.read().unwrap(),
                http.clone(),
                quota.clone(),
            )
            .unwrap();
            let live = Arc::new(crate::adapters::providers::LiveProvider::new(
                initial, quota,
            ));
            let uc = UpdateConfig::new(config.clone(), repo.clone(), live, http);
            let mut payload = snapshot(&config);
            payload.port = 1234;
            uc.execute(payload).unwrap();
            assert_eq!(config.read().unwrap().port, 1234);
            assert_eq!(repo.save_count(), 1);
        }
    }
}
